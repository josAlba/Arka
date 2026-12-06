//! Speed and reliability of the destinations as the UI reads them (SDD §6.11.1): the
//! summary of the measured transfers, the estimates and the recommendation of the wizards.

use arka_domain::shared::ByteSize;
use arka_domain::storage::{DestinationKind, availability, summarize};
use arka_time::Timestamp;

use super::dto::{DestinationSpeedDto, SpeedTierDto};
use super::ports::DestinationStatsRow;
use crate::dto::timestamp;

/// MB/s → bytes per second.
fn bps(mbps: f64) -> u64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let v = (mbps * 1_000_000.0).max(0.0).round() as u64;
    v
}

fn permille(share: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let v = (share.clamp(0.0, 1.0) * 1000.0).round() as u32;
    v
}

/// The summary of a destination (`None`: no statistics yet).
#[must_use]
pub fn speed_of(row: Option<&DestinationStatsRow>, now: Timestamp) -> DestinationSpeedDto {
    let Some(row) = row else {
        return DestinationSpeedDto::unmeasured();
    };
    let summary = summarize(&row.samples);
    let deliveries = row.delivered + row.failed;
    DestinationSpeedDto {
        tier: summary.tier().map(SpeedTierDto::from),
        write_bps: summary.write_mbps.map(bps),
        read_bps: summary.read_mbps.map(bps),
        open_ms: summary.open_ms,
        samples: summary.samples,
        measured_at: summary.measured_at.map(timestamp),
        availability_permille: availability(&row.changes, now).map(permille),
        success_permille: (deliveries > 0).then(|| {
            #[allow(clippy::cast_precision_loss)]
            let share = f64::from(row.delivered) / f64::from(deliveries);
            permille(share)
        }),
        degraded: summary.degraded,
    }
}

/// A rough write speed by kind, for a destination never measured (marked approximate).
#[must_use]
pub const fn assumed_bps(kind: DestinationKind) -> u64 {
    match kind {
        DestinationKind::Sftp
        | DestinationKind::Ftp
        | DestinationKind::S3Compatible
        | DestinationKind::WebDav => 10_000_000,
        DestinationKind::UsbStick => 30_000_000,
        DestinationKind::NetworkShare => 50_000_000,
        DestinationKind::ExternalDisk => 100_000_000,
        DestinationKind::ThisMac => 300_000_000,
    }
}

/// Seconds to write `bytes` to a destination: measured when it can, else assumed. Returns
/// the seconds and whether the estimate is approximate.
#[must_use]
pub fn write_estimate(
    speed: &DestinationSpeedDto,
    kind: DestinationKind,
    bytes: ByteSize,
) -> (u64, bool) {
    match speed.write_bps.filter(|b| *b > 0) {
        Some(rate) => (bytes.bytes().div_ceil(rate), false),
        None => (bytes.bytes().div_ceil(assumed_bps(kind)), true),
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::shared::DestinationId;
    use arka_domain::storage::{SpeedDirection, SpeedOrigin, SpeedSample};
    use arka_time::SignedDuration;

    use super::*;

    #[test]
    fn summary_and_estimates() {
        let now = arka_time::utc_at(2026, 11, 20, 0, 0, 0).unwrap();
        assert_eq!(speed_of(None, now), DestinationSpeedDto::unmeasured());
        let row = DestinationStatsRow {
            destination: DestinationId::new(),
            samples: vec![SpeedSample {
                at: now,
                direction: SpeedDirection::Write,
                origin: SpeedOrigin::Storing,
                bytes: ByteSize::new(200_000_000),
                elapsed_ms: 1000,
                open_ms: None,
            }],
            changes: vec![(now - SignedDuration::from_hours(1), true)],
            delivered: 3,
            failed: 1,
        };
        let dto = speed_of(Some(&row), now);
        assert_eq!(dto.tier, Some(SpeedTierDto::Fast));
        assert_eq!(dto.write_bps, Some(200_000_000));
        assert_eq!(dto.availability_permille, Some(1000));
        assert_eq!(dto.success_permille, Some(750));
        assert_eq!(
            write_estimate(&dto, DestinationKind::UsbStick, ByteSize::new(400_000_000)),
            (2, false)
        );
        assert_eq!(
            write_estimate(
                &DestinationSpeedDto::unmeasured(),
                DestinationKind::UsbStick,
                ByteSize::new(60_000_000)
            ),
            (2, true)
        );
    }
}
