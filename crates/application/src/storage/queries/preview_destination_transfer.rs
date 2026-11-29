//! `PreviewDestinationTransfer` (SDD §6.11.2): the summary of the wizard "Transferir a otro
//! destino": what will be copied, what is already there, what does not fit (FAT32), the
//! free space and the maximum of the new destination, an estimated duration and what changes
//! in each plan.

use arka_domain::catalog::BackupVersion;
use arka_domain::services::DestinationQuotaEvaluator;
use arka_domain::shared::{ByteSize, DestinationId};
use arka_domain::storage::{Destination, DestinationKind, FileSystemKind};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::commands::transfer_destination::scope_of;
use crate::storage::dto::{
    TransferModeDto, TransferPlanChangeDto, TransferPreviewDto, TransferVersionDto,
};
use crate::storage::support::{is_connected, load_destination, quota_inputs, same_location};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewDestinationTransfer {
    pub from_id: String,
    pub to_id: String,
    pub mode: TransferModeDto,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub plan_ids: Option<Vec<String>>,
}

impl Query for PreviewDestinationTransfer {
    type Output = TransferPreviewDto;
    const NAME: &'static str = "PreviewDestinationTransfer";
}

pub struct PreviewDestinationTransferHandler {
    ctx: StorageContext,
}

impl PreviewDestinationTransferHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

/// Without measures of both destinations (SDD §6.11.1): a rough throughput by kind.
const fn assumed_throughput(from: DestinationKind, to: DestinationKind) -> u64 {
    if from.is_remote() || to.is_remote() {
        10_000_000
    } else if matches!(from, DestinationKind::UsbStick) || matches!(to, DestinationKind::UsbStick) {
        30_000_000
    } else {
        100_000_000
    }
}

fn size_in(v: &BackupVersion, d: DestinationId) -> ByteSize {
    v.copy(d)
        .and_then(arka_domain::catalog::VersionCopy::stored_size)
        .unwrap_or_else(|| v.stored_size())
}

#[async_trait]
impl QueryHandler<PreviewDestinationTransfer> for PreviewDestinationTransferHandler {
    #[allow(clippy::too_many_lines)]
    async fn handle(&self, q: PreviewDestinationTransfer) -> Result<TransferPreviewDto, AppError> {
        let from: Destination =
            load_destination(&*self.ctx.destinations, parse_id(&q.from_id)?).await?;
        let to: Destination =
            load_destination(&*self.ctx.destinations, parse_id(&q.to_id)?).await?;
        let scope = scope_of(q.plan_ids.as_deref())?;
        let to_store = self.ctx.stores.store(&to).await.ok();
        let to_connected = is_connected(&self.ctx, &to).await;
        let max_file = match &to_store {
            Some(store) if to_connected => {
                store.file_system().and_then(FileSystemKind::max_file_size)
            }
            _ => None,
        };
        let busy = self
            .ctx
            .transfers
            .active()
            .await?
            .iter()
            .any(|t| t.touches(from.id()) || t.touches(to.id()));
        let servers = self.ctx.servers.list().await?;
        let mut dto = TransferPreviewDto {
            from_id: from.id().to_string(),
            from_name: from.name().as_str().to_owned(),
            from_connected: is_connected(&self.ctx, &from).await,
            to_id: to.id().to_string(),
            to_name: to.name().as_str().to_owned(),
            to_connected,
            same_location: from.id() == to.id() || same_location(&from, &to),
            busy,
            versions: 0,
            bytes: 0,
            already_present: 0,
            already_present_bytes: 0,
            too_large: Vec::new(),
            free_bytes: None,
            quota_left_bytes: None,
            fits: true,
            estimated_seconds: 0,
            estimate_approximate: true,
            plans: Vec::new(),
            decrypts: false,
            needs_unlock: false,
            reencrypts: false,
        };
        for plan in self.ctx.plans.list().await? {
            if !scope.includes(plan.id()) {
                continue;
            }
            let versions: Vec<BackupVersion> = self
                .ctx
                .versions
                .list_by_plan(plan.id())
                .await?
                .into_iter()
                .filter(|v| {
                    !v.status().is_deleted()
                        && v.copy(from.id()).is_some_and(|c| c.state().is_available())
                })
                .collect();
            let role = plan.targets().get(from.id()).map(|t| t.role());
            if versions.is_empty() && role.is_none() {
                continue;
            }
            let (mut count, mut bytes) = (0u32, 0u64);
            for v in &versions {
                let size = size_in(v, from.id());
                if v.is_transferred(from.id(), to.id()) {
                    dto.already_present += 1;
                    dto.already_present_bytes += size.bytes();
                } else if !v.format().is_dedup() && max_file.is_some_and(|m| size.bytes() > m) {
                    dto.too_large.push(TransferVersionDto {
                        version_id: v.id().to_string(),
                        plan_id: plan.id().to_string(),
                        plan_name: plan.name().as_str().to_owned(),
                        created_at: timestamp(v.created_at()),
                        bytes: size.bytes(),
                    });
                } else {
                    dto.versions += 1;
                    dto.bytes += size.bytes();
                }
                count += 1;
                bytes += size.bytes();
            }
            let change = match role {
                None => "keep",
                Some(r) => match plan.targets().get(to.id()) {
                    None => "replace",
                    Some(_) if r == arka_domain::tasks::TargetRole::Primary => "promote",
                    Some(_) => "merge",
                },
            };
            dto.plans.push(TransferPlanChangeDto {
                plan_id: plan.id().to_string(),
                plan_name: plan.name().as_str().to_owned(),
                server_name: servers
                    .iter()
                    .find(|s| s.id() == plan.server_id())
                    .map_or_else(String::new, |s| s.name().as_str().to_owned()),
                role: role
                    .map_or("none", arka_domain::tasks::TargetRole::as_str)
                    .to_owned(),
                change: change.to_owned(),
                versions: count,
                bytes,
            });
        }
        // Space: the last measure of the new destination (or its store now), and its maximum.
        if to_connected && let Some(store) = &to_store {
            dto.free_bytes = store.free_space().await.ok().map(ByteSize::bytes);
        }
        if let Some(quota) = to.quota() {
            let (versions, _) = quota_inputs(&self.ctx, to.id()).await?;
            let used = DestinationQuotaEvaluator::usage(&versions, to.id());
            dto.quota_left_bytes = Some(quota.left(used).bytes());
        }
        let room = match (dto.free_bytes, dto.quota_left_bytes) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        dto.fits = room.is_none_or(|r| dto.bytes <= r);
        // Encryption (SDD §6.11.2): copies in clear in the new destination, or decrypted and
        // encrypted again (the source must be unlocked).
        let sealing = crate::storage::commands::transfer_destination::sealed_in_scope(
            &self.ctx, &from, &to, &scope,
        )
        .await?;
        dto.decrypts = sealing.decrypts;
        dto.reencrypts =
            sealing.needs_identity || (to.encryption().is_some() && from.encryption().is_none());
        if sealing.needs_identity && dto.from_connected {
            let store = self.ctx.stores.store(&from).await?;
            dto.needs_unlock = self.ctx.keys.identity(&from, &*store).await?.is_none();
        }
        // The slower of the two measured speeds (or a rough one by kind, approximate).
        let stats = self.ctx.stats.all().await?;
        let now = self.ctx.clock.now();
        let speed = |d: &Destination| {
            crate::storage::speed::speed_of(stats.iter().find(|r| r.destination == d.id()), now)
        };
        let (from_speed, to_speed) = (speed(&from), speed(&to));
        let measured = from_speed
            .read_bps
            .or(from_speed.write_bps)
            .zip(to_speed.write_bps)
            .map(|(a, b)| a.min(b));
        match measured.filter(|r| *r > 0) {
            Some(rate) => {
                dto.estimated_seconds = dto.bytes.div_ceil(rate);
                dto.estimate_approximate = false;
            }
            None => {
                dto.estimated_seconds =
                    dto.bytes / assumed_throughput(from.kind(), to.kind()).max(1);
            }
        }
        Ok(dto)
    }
}
