//! `rm_destination_stats` (SDD §6.11.1): what the speed and reliability of a destination are
//! computed from — its last measured transfers, its connection changes and its deliveries
//! of the last 30 days. Projected from the storage events; the summary (medians, tiers,
//! availability) is computed when it is read, with the clock of the query.

use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_application::storage::ports::{DestinationStatsReader, DestinationStatsRow};
use arka_domain::DomainEvent;
use arka_domain::shared::{ByteSize, DestinationId};
use arka_domain::storage::{SpeedDirection, SpeedOrigin, SpeedSample, StorageEvent};
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{db_err, from_json, parse, parse_ts, to_json, ts};
use crate::persistence::tx::{read, write};
use crate::persistence::{Database, RebuildableProjector};

const NAME: &str = "destination_stats";
/// Samples kept per destination (both directions).
const KEEP_SAMPLES: usize = 40;
/// Deliveries and connection changes older than this are dropped.
const KEEP_DAYS: i64 = arka_domain::storage::AVAILABILITY_DAYS;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SampleJson {
    at: String,
    direction: String,
    origin: String,
    bytes: u64,
    elapsed_ms: u64,
    #[serde(default)]
    open_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChangeJson {
    at: String,
    connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeliveryJson {
    at: String,
    ok: bool,
}

#[derive(Debug, Default)]
struct Stats {
    samples: Vec<SampleJson>,
    changes: Vec<ChangeJson>,
    deliveries: Vec<DeliveryJson>,
}

/// What an event adds.
enum Change {
    Sample(SampleJson),
    Presence(bool),
    Delivery(bool),
    Remove,
}

fn change_of(event: &StorageEvent) -> Option<(DestinationId, Change, Timestamp)> {
    use StorageEvent as S;
    let at = event.occurred_at();
    let id = event.destination_id();
    Some(match event {
        S::DestinationSpeedMeasured {
            direction,
            origin,
            bytes,
            elapsed_ms,
            open_ms,
            ..
        } => (
            id,
            Change::Sample(SampleJson {
                at: ts(at),
                direction: direction.as_str().to_owned(),
                origin: origin.as_str().to_owned(),
                bytes: bytes.bytes(),
                elapsed_ms: *elapsed_ms,
                open_ms: *open_ms,
            }),
            at,
        ),
        S::DestinationConnected { .. } => (id, Change::Presence(true), at),
        S::DestinationDisconnected { .. } | S::DestinationError { .. } => {
            (id, Change::Presence(false), at)
        }
        S::VersionCopyStored { .. } => (id, Change::Delivery(true), at),
        S::VersionCopyFailed { code, .. } if code == arka_domain::catalog::PLAN_DELETED => {
            return None;
        }
        S::VersionCopyFailed { .. } => (id, Change::Delivery(false), at),
        S::DestinationRemoved { .. } => (id, Change::Remove, at),
        _ => return None,
    })
}

/// Keeps the last samples, the deliveries of the window and the changes of the window plus
/// the one before it (the state at its start).
fn trim(stats: &mut Stats, now: Timestamp) {
    let start = now - SignedDuration::from_hours(KEEP_DAYS * 24);
    let excess = stats.samples.len().saturating_sub(KEEP_SAMPLES);
    stats.samples.drain(..excess);
    stats
        .deliveries
        .retain(|d| parse_ts(&d.at).is_ok_and(|at| at >= start));
    let before = stats
        .changes
        .iter()
        .rposition(|c| parse_ts(&c.at).is_ok_and(|at| at < start));
    if let Some(i) = before {
        stats.changes.drain(..i);
    }
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct DestinationStatsProjector {
    db: Database,
}

impl DestinationStatsProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl Projector for DestinationStatsProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let DomainEvent::Storage(event) = event else {
            return Ok(());
        };
        let Some((id, change, at)) = change_of(event) else {
            return Ok(());
        };
        let id = id.to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                if matches!(change, Change::Remove) {
                    sqlx::query("DELETE FROM rm_destination_stats WHERE destination_id = ?")
                        .bind(&id)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                    return Ok(());
                }
                let row: Option<(String, String, String)> = sqlx::query_as(
                    "SELECT samples_json, changes_json, deliveries_json
                     FROM rm_destination_stats WHERE destination_id = ?",
                )
                .bind(&id)
                .fetch_optional(&mut *c)
                .await
                .map_err(db_err)?;
                let mut stats = match row {
                    Some((s, ch, d)) => Stats {
                        samples: from_json(&s)?,
                        changes: from_json(&ch)?,
                        deliveries: from_json(&d)?,
                    },
                    None => Stats::default(),
                };
                match change {
                    Change::Sample(s) => stats.samples.push(s),
                    Change::Presence(connected) => {
                        if stats
                            .changes
                            .last()
                            .is_none_or(|l| l.connected != connected)
                        {
                            stats.changes.push(ChangeJson {
                                at: ts(at),
                                connected,
                            });
                        }
                    }
                    Change::Delivery(ok) => stats.deliveries.push(DeliveryJson { at: ts(at), ok }),
                    Change::Remove => {}
                }
                trim(&mut stats, at);
                sqlx::query(
                    "INSERT INTO rm_destination_stats
                        (destination_id, samples_json, changes_json, deliveries_json, updated_at)
                     VALUES (?, ?, ?, ?, ?)
                     ON CONFLICT(destination_id) DO UPDATE SET
                        samples_json = excluded.samples_json,
                        changes_json = excluded.changes_json,
                        deliveries_json = excluded.deliveries_json,
                        updated_at = excluded.updated_at",
                )
                .bind(&id)
                .bind(to_json(&stats.samples)?)
                .bind(to_json(&stats.changes)?)
                .bind(to_json(&stats.deliveries)?)
                .bind(ts(at))
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for DestinationStatsProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM rm_destination_stats")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}

/// Reads `rm_destination_stats`.
#[derive(Debug, Clone)]
pub struct SqliteDestinationStats {
    db: Database,
}

impl SqliteDestinationStats {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

fn row(
    id: &str,
    samples: &str,
    changes: &str,
    deliveries: &str,
) -> Result<DestinationStatsRow, RepoError> {
    let samples: Vec<SampleJson> = from_json(samples)?;
    let changes: Vec<ChangeJson> = from_json(changes)?;
    let deliveries: Vec<DeliveryJson> = from_json(deliveries)?;
    Ok(DestinationStatsRow {
        destination: parse(id)?,
        samples: samples
            .into_iter()
            .filter_map(|s| {
                Some(SpeedSample {
                    at: parse_ts(&s.at).ok()?,
                    direction: SpeedDirection::parse(&s.direction)?,
                    origin: SpeedOrigin::parse(&s.origin)?,
                    bytes: ByteSize::new(s.bytes),
                    elapsed_ms: s.elapsed_ms,
                    open_ms: s.open_ms,
                })
            })
            .collect(),
        changes: changes
            .into_iter()
            .filter_map(|c| Some((parse_ts(&c.at).ok()?, c.connected)))
            .collect(),
        delivered: u32::try_from(deliveries.iter().filter(|d| d.ok).count()).unwrap_or(u32::MAX),
        failed: u32::try_from(deliveries.iter().filter(|d| !d.ok).count()).unwrap_or(u32::MAX),
    })
}

#[async_trait]
impl DestinationStatsReader for SqliteDestinationStats {
    async fn all(&self) -> Result<Vec<DestinationStatsRow>, RepoError> {
        let rows: Vec<(String, String, String, String)> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT destination_id, samples_json, changes_json, deliveries_json
                     FROM rm_destination_stats",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.iter().map(|(id, s, c, d)| row(id, s, c, d)).collect()
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn trims_to_the_window() {
        let now = arka_time::utc_at(2026, 11, 28, 0, 0, 0).unwrap();
        let at = |days: i64| ts(now - SignedDuration::from_hours(days * 24));
        let mut stats = Stats {
            samples: (0..50)
                .map(|_| SampleJson {
                    at: at(1),
                    direction: "write".into(),
                    origin: "storing".into(),
                    bytes: 1,
                    elapsed_ms: 1,
                    open_ms: None,
                })
                .collect(),
            changes: vec![
                ChangeJson {
                    at: at(60),
                    connected: true,
                },
                ChangeJson {
                    at: at(40),
                    connected: false,
                },
                ChangeJson {
                    at: at(10),
                    connected: true,
                },
            ],
            deliveries: vec![
                DeliveryJson {
                    at: at(40),
                    ok: true,
                },
                DeliveryJson {
                    at: at(2),
                    ok: false,
                },
            ],
        };
        trim(&mut stats, now);
        assert_eq!(stats.samples.len(), KEEP_SAMPLES);
        assert_eq!(
            stats.changes.len(),
            2,
            "the state at the start of the window stays"
        );
        assert_eq!(stats.deliveries.len(), 1);
        let r = row(
            &DestinationId::new().to_string(),
            &to_json(&stats.samples).unwrap(),
            &to_json(&stats.changes).unwrap(),
            &to_json(&stats.deliveries).unwrap(),
        )
        .unwrap();
        assert_eq!((r.delivered, r.failed), (0, 1));
        assert_eq!(r.changes.len(), 2);
    }
}
