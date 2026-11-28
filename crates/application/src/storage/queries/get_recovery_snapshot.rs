//! `GetRecoverySnapshot` (SDD §16.2, step 3): the configuration snapshot of a source (its
//! XML, and the password of its secrets when the destination encrypts, decrypted with its
//! unlocked identity) and what its catalog describes. The wizard then uses `PreviewImport`
//! and `ImportConfig` with them, and `RebuildCatalog`.

use arka_domain::shared::DestinationId;
use async_trait::async_trait;
use secrecy::ExposeSecret;

use crate::bus::{Query, QueryHandler};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::RecoverySnapshotDto;
use crate::storage::ports::CatalogSnapshotCodec;
use crate::storage::snapshot::{
    CATALOG_FILE, CONFIG_FILE, SEALED_CONFIG_FILE, SEALED_PASSWORD_FILE,
};
use crate::storage::support::{connected_store, load_destination};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetRecoverySnapshot {
    pub destination_id: String,
}

impl Query for GetRecoverySnapshot {
    type Output = RecoverySnapshotDto;
    const NAME: &'static str = "GetRecoverySnapshot";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct GetRecoverySnapshotHandler {
    ctx: StorageContext,
    catalog: std::sync::Arc<dyn CatalogSnapshotCodec>,
}

impl GetRecoverySnapshotHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext, catalog: std::sync::Arc<dyn CatalogSnapshotCodec>) -> Self {
        Self {
            ctx: ctx.clone(),
            catalog,
        }
    }
}

fn utf8(bytes: Vec<u8>) -> Result<String, AppError> {
    String::from_utf8(bytes).map_err(|_| AppError::Internal("the snapshot is not UTF-8".into()))
}

#[async_trait]
impl QueryHandler<GetRecoverySnapshot> for GetRecoverySnapshotHandler {
    async fn handle(&self, q: GetRecoverySnapshot) -> Result<RecoverySnapshotDto, AppError> {
        let destination =
            load_destination(&*self.ctx.destinations, parse_id(&q.destination_id)?).await?;
        let store = connected_store(&self.ctx, &destination).await?;
        let mut dto = RecoverySnapshotDto {
            destination_id: destination.id().to_string(),
            encrypted: false,
            xml: None,
            secrets_password: None,
            versions: 0,
            last_copy_at: None,
        };
        if let Some(sealed) = store.read_meta(SEALED_CONFIG_FILE).await? {
            dto.encrypted = true;
            let identity = self.ctx.keys.require(&destination, &*store).await?;
            let encryptor = self.ctx.keys.encryptor();
            dto.xml = Some(utf8(encryptor.decrypt_bytes(&identity, sealed).await?)?);
            if let Some(password) = store.read_meta(SEALED_PASSWORD_FILE).await? {
                let password = utf8(encryptor.decrypt_bytes(&identity, password).await?)?;
                dto.secrets_password = Some(
                    secrecy::SecretString::from(password)
                        .expose_secret()
                        .to_owned(),
                );
            }
        } else if let Some(clear) = store.read_meta(CONFIG_FILE).await? {
            dto.xml = Some(utf8(clear)?);
        }
        if let Some(bytes) = store.read_meta(CATALOG_FILE).await? {
            let entries = self.catalog.decode(&bytes)?;
            dto.versions = u32::try_from(entries.len()).unwrap_or(u32::MAX);
            dto.last_copy_at = entries.iter().map(|e| e.created_at).max().map(timestamp);
        }
        Ok(dto)
    }
}
