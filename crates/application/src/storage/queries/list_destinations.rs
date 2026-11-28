//! `ListDestinations` (Destinos screen and the fourth column of the schematic): the read
//! model `rm_destinations`, the last space measure (`rm_space`) and, for volumes, whether
//! they are mounted now (live, `VolumeWatcher`).

use arka_domain::ops::{SpaceLevel, SpaceSubject};
use arka_domain::shared::ByteSize;
use arka_domain::storage::DestinationKind;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::{LineState, timestamp};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::{DestinationDto, bare_destination};
use crate::storage::ports::{DestinationRow, mounted_volume};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListDestinations {}

impl Query for ListDestinations {
    type Output = Vec<DestinationDto>;
    const NAME: &'static str = "ListDestinations";
}

pub struct ListDestinationsHandler {
    ctx: StorageContext,
}

impl ListDestinationsHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<ListDestinations> for ListDestinationsHandler {
    async fn handle(&self, _q: ListDestinations) -> Result<Vec<DestinationDto>, AppError> {
        list(&self.ctx).await
    }
}

/// Every destination as a card / node (also used by `GetSchematic` and the detail).
pub async fn list(ctx: &StorageContext) -> Result<Vec<DestinationDto>, AppError> {
    let rows = ctx.reader.list().await?;
    let space = ctx.space.paths(None).await?;
    let transfers = ctx.transfers.active().await?;
    let stats = ctx.stats.all().await?;
    let now = ctx.clock.now();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let subject = if row.destination.is_default() {
            SpaceSubject::ThisMac
        } else {
            SpaceSubject::Destination(row.destination.id())
        };
        let measure = space.iter().find(|p| p.subject == subject);
        let mut dto = card(ctx, &row, measure);
        dto.transfer_id = transfers
            .iter()
            .find(|t| t.touches(row.destination.id()))
            .map(|t| t.id().to_string());
        dto.speed = crate::storage::speed::speed_of(
            stats.iter().find(|r| r.destination == row.destination.id()),
            now,
        );
        if let Some(encryption) = dto.encryption.as_mut() {
            let id = row.destination.id();
            encryption.unlocked = ctx.keys.is_unlocked(id);
            encryption.remembered = ctx.keys.is_remembered(id).await;
        }
        out.push(dto);
    }
    Ok(out)
}

fn card(
    ctx: &StorageContext,
    row: &DestinationRow,
    measure: Option<&crate::space::ports::SpacePathRow>,
) -> DestinationDto {
    let d = &row.destination;
    let mut dto = bare_destination(d);
    let volume = d
        .location()
        .volume()
        .and_then(|v| mounted_volume(&*ctx.volumes, v));
    // Volumes: mounted now decides (the watcher is fresher than the stored status).
    let mounted = match d.kind() {
        DestinationKind::ThisMac => true,
        DestinationKind::ExternalDisk
        | DestinationKind::UsbStick
        | DestinationKind::NetworkShare => volume.is_some(),
        DestinationKind::Sftp
        | DestinationKind::Ftp
        | DestinationKind::S3Compatible
        | DestinationKind::WebDav => d.status().is_connected(),
    };
    dto.mounted = mounted;
    dto.file_system = volume.as_ref().map(|v| v.file_system.as_str().to_owned());
    dto.versions = row.versions;
    dto.used_by_arka = row.used_bytes;
    dto.pending = row.pending;
    dto.failed = row.failed;
    dto.last_delivery_at = row.last_delivery_at.map(timestamp);
    dto.plans = row.plans;
    dto.primary_of = row.primary_of;
    // The disk, or the maximum space when it is tighter (SDD §6.11.3): `low` from its
    // warning, `critical` once full.
    let level = worst(
        measure.map_or(SpaceLevel::Unknown, |m| m.level),
        quota_level(d, ByteSize::new(row.used_bytes)),
    );
    dto.space_level = level.as_str().to_owned();
    if let Some(reading) = measure.and_then(|m| m.reading.as_ref()) {
        dto.total_bytes = reading.total().map(|t| t.bytes());
        dto.free_bytes = Some(reading.free().bytes());
    } else if let Some(v) = &volume {
        dto.total_bytes = Some(v.total.bytes());
        dto.free_bytes = Some(v.free.bytes());
    }
    dto.line_state = line_state(row, mounted, level);
    dto
}

/// The level the maximum space of a destination gives (`Unknown` without one).
#[must_use]
pub fn quota_level(d: &arka_domain::storage::Destination, used: ByteSize) -> SpaceLevel {
    match d.quota() {
        None => SpaceLevel::Unknown,
        Some(q) if used >= q.max() || d.is_quota_exceeded() => SpaceLevel::Critical,
        Some(q) if used >= q.warn_at() => SpaceLevel::Low,
        Some(_) => SpaceLevel::Ok,
    }
}

const fn rank(l: SpaceLevel) -> u8 {
    match l {
        SpaceLevel::Unknown => 0,
        SpaceLevel::Ok => 1,
        SpaceLevel::Low => 2,
        SpaceLevel::Critical => 3,
    }
}

fn worst(a: SpaceLevel, b: SpaceLevel) -> SpaceLevel {
    if rank(b) > rank(a) { b } else { a }
}

/// The state of the line Mac → destination (SDD §14.3; *Copiando* comes live from
/// `destination://progress`).
#[must_use]
pub fn line_state(row: &DestinationRow, mounted: bool, level: SpaceLevel) -> LineState {
    let d = &row.destination;
    if !d.is_enabled() {
        LineState::Disabled
    } else if !mounted {
        LineState::Offline
    } else if matches!(
        d.status(),
        arka_domain::storage::DestinationStatus::Unavailable { .. }
    ) || row.failed > 0
        || level == SpaceLevel::Critical
    {
        LineState::Error
    } else if level == SpaceLevel::Low {
        LineState::Warning
    } else if row.pending > 0 {
        LineState::Pending
    } else {
        LineState::Healthy
    }
}
