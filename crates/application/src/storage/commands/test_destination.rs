//! `TestDestination` ("Probar"): reaches the destination, measures its space and records
//! whether it is connected. A draft (not saved yet) can be tested from the wizard.

use std::time::Instant;

use arka_domain::shared::DestinationId;
use arka_domain::storage::{Destination, DestinationKind, DestinationName};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::ports::StoreError;
use crate::storage::StorageContext;
use crate::storage::dto::{DestinationKindDto, DestinationLocationInput, DestinationTestDto};
use crate::storage::ports::mounted_volume;
use crate::storage::support::{load_destination, parse_location};
use crate::support::{parse_id, store_secrets};

/// What to test: a stored destination or the draft of the wizard.
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TestDestination {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub destination_id: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub draft: Option<DestinationDraftInput>,
    /// Also measure the speed (64 MB, or 16 MB on a remote destination; SDD §6.11.1).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub measure: bool,
}

/// The kind and location of a destination being created.
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DestinationDraftInput {
    pub kind: DestinationKindDto,
    pub location: DestinationLocationInput,
}

impl DestinationDraftInput {
    /// A transient aggregate (never saved): its id is new, so its secrets go under their own
    /// references while the test runs.
    pub(crate) fn build(
        &self,
        ctx: &StorageContext,
    ) -> Result<
        (
            Destination,
            Vec<(arka_domain::inventory::SecretRef, secrecy::SecretString)>,
        ),
        AppError,
    > {
        let id = DestinationId::new();
        let (location, secrets) = parse_location(&self.location, id, None)?;
        let destination = Destination::add(
            id,
            DestinationName::new("draft")?,
            DestinationKind::from(self.kind),
            location,
            ctx.clock.now(),
        )?;
        Ok((destination, secrets))
    }
}

impl Command for TestDestination {
    type Output = DestinationTestDto;
    const NAME: &'static str = "TestDestination";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        match (&self.destination_id, &self.draft) {
            (Some(id), None) => parse_id::<DestinationId>(id).map(drop),
            (None, Some(_)) => Ok(()),
            _ => Err(arka_domain::DomainError::InvalidValue {
                field: "destination",
                reason: "give a destination or a draft".into(),
            }
            .into()),
        }
    }
}

pub struct TestDestinationHandler {
    ctx: StorageContext,
}

impl TestDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

fn failed(code: &str, message: String) -> DestinationTestDto {
    DestinationTestDto {
        ok: false,
        code: Some(code.to_owned()),
        message: Some(message),
        total_bytes: None,
        free_bytes: None,
        file_system: None,
        max_file_bytes: None,
        latency_ms: None,
        host_key: None,
        write_bps: None,
        read_bps: None,
        speed_tier: None,
    }
}

/// The key the access trusts already (SFTP host key, FTPS certificate).
const fn trusted_key(
    access: &arka_domain::inventory::Access,
) -> Option<&arka_domain::inventory::HostKeyFingerprint> {
    use arka_domain::inventory::Access;
    match access {
        Access::Sftp { host_key, .. } => host_key.as_ref(),
        Access::Ftp { certificate, .. } => certificate.as_ref(),
        _ => None,
    }
}

#[async_trait]
impl CommandHandler<TestDestination> for TestDestinationHandler {
    async fn handle(&self, cmd: TestDestination) -> Result<DestinationTestDto, AppError> {
        let (destination, draft_secrets) = match (&cmd.destination_id, &cmd.draft) {
            (Some(id), _) => (
                load_destination(&*self.ctx.destinations, parse_id(id)?).await?,
                Vec::new(),
            ),
            (None, Some(draft)) => draft.build(&self.ctx)?,
            (None, None) => return Err(AppError::Internal("validated".into())),
        };
        let is_draft = !draft_secrets.is_empty() || cmd.destination_id.is_none();
        store_secrets(&*self.ctx.secrets, &draft_secrets).await?;
        // A remote destination first meets its server: an unknown key is shown to confirm.
        if let arka_domain::storage::DestinationLocation::Remote { host, access, .. } =
            destination.location()
            && let Some(report) = self.probe_key(&destination, host, access).await
        {
            if is_draft {
                let refs: Vec<arka_domain::inventory::SecretRef> =
                    draft_secrets.iter().map(|(r, _)| r.clone()).collect();
                crate::support::forget_secrets(&*self.ctx.secrets, &refs).await;
            }
            return Ok(report);
        }
        let started = Instant::now();
        let result = async {
            let store = self.ctx.stores.store(&destination).await?;
            let status = store.status().await?;
            // Object storage and WebDAV answer a listing with read-only credentials too:
            // writing and deleting a small probe proves they can keep copies.
            if status.mounted
                && matches!(
                    destination.kind(),
                    DestinationKind::S3Compatible | DestinationKind::WebDav
                )
            {
                let probe = format!("probe/{}.txt", DestinationId::new());
                store.write_meta(&probe, b"arka".to_vec()).await?;
                store.remove_meta(&probe).await?;
            }
            Ok::<_, StoreError>((store, status))
        }
        .await;
        let latency = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if is_draft {
            self.ctx.stores.forget(destination.id());
            let refs: Vec<_> = draft_secrets.into_iter().map(|(r, _)| r).collect();
            crate::support::forget_secrets(&*self.ctx.secrets, &refs).await;
        }
        let volume = destination
            .location()
            .volume()
            .and_then(|v| mounted_volume(&*self.ctx.volumes, v));
        let report = match result {
            Ok((store, status)) if status.mounted => {
                let measured = if cmd.measure && !volume.as_ref().is_some_and(|v| v.read_only) {
                    self.measure(&destination, store.clone(), is_draft).await
                } else {
                    None
                };
                let file_system = store
                    .file_system()
                    .or_else(|| volume.as_ref().map(|v| v.file_system));
                if volume.as_ref().is_some_and(|v| v.read_only) {
                    failed("readOnly", "El volumen es de solo lectura".into())
                } else {
                    DestinationTestDto {
                        ok: true,
                        code: None,
                        message: None,
                        total_bytes: Some(status.total.bytes()),
                        free_bytes: Some(status.free.bytes()),
                        file_system: file_system.map(|f| f.as_str().to_owned()),
                        max_file_bytes: file_system.and_then(|f| f.max_file_size()),
                        latency_ms: Some(latency),
                        host_key: None,
                        write_bps: measured.map(|m| m.0),
                        read_bps: measured.and_then(|m| m.1),
                        speed_tier: measured.map(|m| {
                            #[allow(clippy::cast_precision_loss)]
                            let mbps = m.0 as f64 / 1_000_000.0;
                            arka_domain::storage::SpeedTier::from_write_mbps(mbps).into()
                        }),
                    }
                }
            }
            Ok(_) => failed(
                "disconnected",
                format!("{} no está conectado", destination.name()),
            ),
            Err(e) => failed(e.code(), e.to_string()),
        };
        if !is_draft {
            self.record(destination.id(), &report).await?;
        }
        Ok(report)
    }
}

impl TestDestinationHandler {
    /// The quick measure: `(write bps, read bps)`. Recorded as the first samples of a stored
    /// destination (not of a draft).
    async fn measure(
        &self,
        destination: &Destination,
        store: std::sync::Arc<dyn crate::ports::DestinationStore>,
        is_draft: bool,
    ) -> Option<(u64, Option<u64>)> {
        let bytes = if destination.kind().is_remote() {
            arka_domain::shared::ByteSize::new(16 * 1024 * 1024)
        } else {
            arka_domain::shared::ByteSize::new(64 * 1024 * 1024)
        };
        let m = match self.ctx.probe.measure(store, bytes).await {
            Ok(m) => m,
            Err(e) => {
                tracing::info!(destination = %destination.id(), error = %e, "speed not measured");
                return None;
            }
        };
        let rate = |ms: u64| m.bytes.bytes().saturating_mul(1000) / ms.max(1);
        if !is_draft {
            use arka_domain::storage::{SpeedDirection, SpeedOrigin};
            let now = self.ctx.clock.now();
            crate::storage::support::record_speed(
                &*self.ctx.outbox,
                destination.id(),
                SpeedDirection::Write,
                SpeedOrigin::Probe,
                m.bytes,
                m.write_ms,
                None,
                false,
                now,
            )
            .await;
            if let Some(read_ms) = m.read_ms {
                crate::storage::support::record_speed(
                    &*self.ctx.outbox,
                    destination.id(),
                    SpeedDirection::Read,
                    SpeedOrigin::Probe,
                    m.bytes,
                    read_ms,
                    None,
                    false,
                    now,
                )
                .await;
            }
        }
        Some((rate(m.write_ms), m.read_ms.map(rate)))
    }

    /// `Some(report)` when the server presents a key nobody trusted yet, or cannot be reached.
    async fn probe_key(
        &self,
        destination: &Destination,
        host: &arka_domain::inventory::Host,
        access: &arka_domain::inventory::Access,
    ) -> Option<DestinationTestDto> {
        let tester = self.ctx.connectors.tester(access.kind()).ok()?;
        let conn = match crate::support::resolve_access(
            &*self.ctx.secrets,
            arka_domain::shared::ServerId::from_uuid(*destination.id().as_uuid()),
            host,
            access,
            arka_domain::tasks::BackupOptions::default().connect_timeout(),
        )
        .await
        {
            Ok(conn) => conn,
            Err(e) => return Some(failed("SecretMissing", e.to_string())),
        };
        // A key never confirmed stops the test before logging in (TOFU, SDD §16).
        match crate::ports::AccessTestReport::settle(tester.test(&conn).await) {
            Ok(report) => match (report.host_key, trusted_key(access)) {
                (Some(presented), None) => Some(DestinationTestDto {
                    code: Some("hostKeyUnknown".into()),
                    message: Some(format!(
                        "Confirma la huella de {host} para usarlo como destino"
                    )),
                    host_key: Some(presented.as_str().to_owned()),
                    ..failed("hostKeyUnknown", String::new())
                }),
                _ => None,
            },
            Err(e) => Some(failed(e.kind.code(), e.message)),
        }
    }

    /// The test tells whether the destination is connected (events for the alerts).
    async fn record(&self, id: DestinationId, report: &DestinationTestDto) -> Result<(), AppError> {
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        let now = self.ctx.clock.now();
        let changed = match (report.ok, report.code.as_deref()) {
            (true, _) => destination.mark_connected(now)?,
            (false, Some("disconnected" | "DestinationUnavailable")) => {
                destination.mark_disconnected(now)?
            }
            (false, code) => destination.mark_unavailable(
                code.unwrap_or("unknown"),
                report.message.clone().unwrap_or_default(),
                now,
            )?,
        };
        if changed {
            self.ctx.destinations.save(&mut destination).await?;
        }
        if report.ok {
            self.ctx.sync.deliver_now(Some(id));
        }
        Ok(())
    }
}
