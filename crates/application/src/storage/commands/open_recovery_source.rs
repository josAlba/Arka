//! `OpenRecoverySource` (SDD §16.2, "Recuperar desde mis copias", step 1–2): makes the chosen
//! source a destination of this Arka (a volume with a repository is added like in the
//! destination wizard; a known destination is used as it is) and, when it holds keys, opens
//! them with the password or the recovery key. A destination that encrypted its copies in the
//! previous Arka encrypts them again here, with the same keys. Returns the destination id.

use arka_domain::shared::DestinationId;
use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationName, RelativePath, VolumeUuid,
};
use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Command, CommandHandler};
use crate::error::{AppError, CryptoProblem};
use crate::storage::StorageContext;
use crate::storage::crypto::{Credential, IDENTITY_FILE};
use crate::storage::dto::DestinationKindDto;
use crate::storage::ports::mounted_volume;
use crate::storage::support::{connected_store, ensure_name_free, load_destination};
use crate::support::parse_id;

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct OpenRecoverySource {
    /// A destination already known.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub destination_id: Option<String>,
    /// Or a volume with a repository (`DetectRecoverySources`).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub volume_uuid: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub root: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub kind: Option<DestinationKindDto>,
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub password: Option<SecretString>,
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub recovery_key: Option<SecretString>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub remember: bool,
}

impl Command for OpenRecoverySource {
    type Output = String;
    const NAME: &'static str = "OpenRecoverySource";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        match (&self.destination_id, &self.volume_uuid) {
            (Some(id), _) => parse_id::<DestinationId>(id).map(drop),
            (None, Some(uuid)) => {
                VolumeUuid::new(uuid)?;
                RelativePath::new(self.root.as_deref().unwrap_or_default())?;
                Ok(())
            }
            (None, None) => Err(arka_domain::DomainError::InvalidValue {
                field: "source",
                reason: "give a destination or a volume".into(),
            }
            .into()),
        }
    }
}

pub struct OpenRecoverySourceHandler {
    ctx: StorageContext,
}

impl OpenRecoverySourceHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }

    /// The destination of a volume with a repository: the one already known, or a new one.
    async fn volume_destination(
        &self,
        cmd: &OpenRecoverySource,
        uuid: &str,
    ) -> Result<Destination, AppError> {
        let volume = VolumeUuid::new(uuid)?;
        let root = RelativePath::new(cmd.root.as_deref().unwrap_or_default())?;
        for d in self.ctx.destinations.list().await? {
            if matches!(d.location(), DestinationLocation::Volume { volume: v, root: r, .. }
                if *v == volume && *r == root)
            {
                return Ok(d);
            }
        }
        let info = mounted_volume(&*self.ctx.volumes, &volume)
            .ok_or_else(|| AppError::Unavailable(format!("el volumen {uuid} no está conectado")))?;
        let kind = cmd.kind.map_or_else(
            || {
                DestinationKind::from(
                    crate::storage::dto::VolumeKindDto::from(info.kind).suggested(),
                )
            },
            DestinationKind::from,
        );
        let kind = if kind == DestinationKind::ThisMac {
            DestinationKind::ExternalDisk
        } else {
            kind
        };
        let mut name = DestinationName::new(&info.name)?;
        let mut n = 2;
        while ensure_name_free(&*self.ctx.destinations, &name, None)
            .await
            .is_err()
        {
            name = DestinationName::new(format!("{} ({n})", info.name))?;
            n += 1;
        }
        let mut destination = Destination::add(
            DestinationId::new(),
            name,
            kind,
            DestinationLocation::Volume {
                volume,
                root,
                share: None,
            },
            self.ctx.clock.now(),
        )?;
        destination.mark_connected(self.ctx.clock.now())?;
        self.ctx.destinations.save(&mut destination).await?;
        Ok(destination)
    }
}

#[async_trait]
impl CommandHandler<OpenRecoverySource> for OpenRecoverySourceHandler {
    async fn handle(&self, cmd: OpenRecoverySource) -> Result<String, AppError> {
        let mut destination = match (&cmd.destination_id, &cmd.volume_uuid) {
            (Some(id), _) => load_destination(&*self.ctx.destinations, parse_id(id)?).await?,
            (None, Some(uuid)) => self.volume_destination(&cmd, uuid).await?,
            (None, None) => return Err(AppError::Internal("validated".into())),
        };
        let id = destination.id();
        let store = connected_store(&self.ctx, &destination).await?;
        if store.read_meta(IDENTITY_FILE).await?.is_none() {
            return Ok(id.to_string());
        }
        // Encrypted copies: open the keys (from this session, the keychain, or what was typed).
        let identity = match (&cmd.password, &cmd.recovery_key) {
            (Some(p), _) => {
                self.ctx
                    .keys
                    .unlock(
                        &destination,
                        &*store,
                        &Credential::Password(p.clone()),
                        cmd.remember,
                    )
                    .await?
            }
            (None, Some(k)) => {
                self.ctx
                    .keys
                    .unlock(
                        &destination,
                        &*store,
                        &Credential::RecoveryKey(k.clone()),
                        false,
                    )
                    .await?
            }
            (None, None) => self
                .ctx
                .keys
                .identity(&destination, &*store)
                .await?
                .ok_or_else(|| AppError::Crypto(CryptoProblem::Locked(id.to_string())))?,
        };
        // It encrypted in the previous Arka: it keeps encrypting with the same keys.
        if destination.encryption().is_none() {
            let mut keys = self.ctx.keys.encryptor().keys_of(&identity)?.into_iter();
            if let Some((key, recipient)) = keys.next() {
                destination.enable_encryption(
                    recipient,
                    key,
                    keys.collect(),
                    self.ctx.clock.now(),
                )?;
                self.ctx.destinations.save(&mut destination).await?;
            }
        }
        // Its incremental copies bring the deduplication key back (SDD §16.4).
        if let Err(e) = self.ctx.repositories.adopt_key(&destination).await {
            tracing::warn!(destination = %id, error = %e, "deduplication key not adopted");
        }
        Ok(id.to_string())
    }
}
