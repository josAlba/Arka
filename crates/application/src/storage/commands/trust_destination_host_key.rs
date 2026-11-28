//! `TrustDestinationHostKey`: the user confirms the SSH host key (SFTP) or TLS certificate
//! (FTPS) a remote destination presented in "Probar" (TOFU, SDD §16), like `TrustHostKey`
//! for the servers.

use arka_domain::shared::DestinationId;
use arka_domain::storage::DestinationLocation;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::commands::inputs::fingerprint;
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::support::{load_destination, with_host_key};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TrustDestinationHostKey {
    pub destination_id: String,
    /// `SHA256:…` as reported by `TestDestination`.
    pub fingerprint: String,
}

impl Command for TrustDestinationHostKey {
    type Output = ();
    const NAME: &'static str = "TrustDestinationHostKey";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id)?;
        fingerprint(&self.fingerprint).map(drop)
    }
}

pub struct TrustDestinationHostKeyHandler {
    ctx: StorageContext,
}

impl TrustDestinationHostKeyHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<TrustDestinationHostKey> for TrustDestinationHostKeyHandler {
    async fn handle(&self, cmd: TrustDestinationHostKey) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        let DestinationLocation::Remote { host, access, root } = destination.location().clone()
        else {
            return Err(AppError::Unavailable(
                "solo los destinos SFTP y FTP tienen huella".into(),
            ));
        };
        let location = DestinationLocation::Remote {
            host,
            access: with_host_key(access, Some(fingerprint(&cmd.fingerprint)?)),
            root,
        };
        destination.update(
            destination.name().clone(),
            destination.kind(),
            location,
            self.ctx.clock.now(),
        )?;
        self.ctx.destinations.save(&mut destination).await?;
        self.ctx.stores.forget(id);
        self.ctx.sync.deliver_now(Some(id));
        Ok(())
    }
}
