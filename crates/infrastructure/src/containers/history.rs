//! The aggregated history of the container metrics (SDD §10.5, phase 3): the samples of the
//! monitor (every 2 s while someone looks, every 60 s in the background with `Always`) are
//! averaged into **1-minute points kept 24 h** and **1-hour points kept 30 days**, in
//! `container_metrics`, by container name. Only aggregates are stored: never raw samples,
//! environment variables or logs.
//!
//! - [`MinuteAccumulator`] (pure) turns samples into minute points; a minute closes when a
//!   sample of a later minute arrives or when [`SqliteMetricsHistory::flush`] passes it.
//! - Each closed minute is written and **merged into its hour** at once (a weighted average
//!   and the maxima): that is the downsampling, with no second pass.
//! - [`SqliteMetricsHistory::purge`] deletes what is older than 24 h / 30 days (at most once
//!   an hour from `record`).

use std::collections::HashMap;
use std::sync::Mutex;

use arka_application::containers::dto::ContainerMetricsDto;
use arka_application::containers::ports::{HistoryResolution, MetricsHistoryReader, MetricsPoint};
use arka_application::ports::RepoError;
use arka_domain::shared::ServerId;
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;

use crate::persistence::Database;
use crate::persistence::codec::db_err;
use crate::persistence::tx::{read, write};

/// What the monitor hands to the history.
#[async_trait]
pub trait MetricsRecorder: Send + Sync {
    /// The rates of the running containers of `server` at `at` (by container name).
    async fn record(
        &self,
        server: ServerId,
        samples: Vec<(String, ContainerMetricsDto)>,
        at: Timestamp,
    );
    /// Closes the minutes of `server` that ended before `now` (the connection closes).
    async fn flush(&self, server: ServerId, now: Timestamp);
}

/// Start of the minute or hour of `at` (Unix seconds).
#[must_use]
pub fn bucket(at: Timestamp, resolution: HistoryResolution) -> i64 {
    let step = resolution.step().as_secs();
    at.as_second().div_euclid(step) * step
}

/// Sums of the samples of one open minute.
#[derive(Debug, Clone, PartialEq)]
struct Acc {
    bucket: i64,
    n: u32,
    cpu_sum: f64,
    cpu_max: f64,
    mem_sum: f64,
    mem_max: f64,
    mem_limit: Option<u64>,
    rx: f64,
    tx: f64,
    br: f64,
    bw: f64,
}

impl Acc {
    fn new(bucket: i64) -> Self {
        Self {
            bucket,
            n: 0,
            cpu_sum: 0.0,
            cpu_max: 0.0,
            mem_sum: 0.0,
            mem_max: 0.0,
            mem_limit: None,
            rx: 0.0,
            tx: 0.0,
            br: 0.0,
            bw: 0.0,
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn add(&mut self, m: &ContainerMetricsDto) {
        let mem = m.memory_bytes as f64;
        self.n += 1;
        self.cpu_sum += m.cpu_percent;
        self.cpu_max = self.cpu_max.max(m.cpu_percent);
        self.mem_sum += mem;
        self.mem_max = self.mem_max.max(mem);
        self.mem_limit = m.memory_limit_bytes.or(self.mem_limit);
        self.rx += m.net_rx_bps;
        self.tx += m.net_tx_bps;
        self.br += m.block_read_bps;
        self.bw += m.block_write_bps;
    }

    fn point(&self) -> MetricsPoint {
        let n = f64::from(self.n.max(1));
        MetricsPoint {
            at: arka_time::from_unix_seconds(self.bucket).unwrap_or_default(),
            samples: self.n,
            cpu_avg: self.cpu_sum / n,
            cpu_max: self.cpu_max,
            memory_avg: self.mem_sum / n,
            memory_max: self.mem_max,
            memory_limit: self.mem_limit,
            net_rx: self.rx / n,
            net_tx: self.tx / n,
            block_read: self.br / n,
            block_write: self.bw / n,
        }
    }
}

/// Turns samples into 1-minute points (pure; the caller gives the time).
#[derive(Debug, Default)]
pub struct MinuteAccumulator {
    open: HashMap<(ServerId, String), Acc>,
}

impl MinuteAccumulator {
    /// Adds a sample; returns the minute it closed (a sample of a later minute arrived).
    pub fn add(
        &mut self,
        server: ServerId,
        name: &str,
        m: &ContainerMetricsDto,
        at: Timestamp,
    ) -> Option<MetricsPoint> {
        let b = bucket(at, HistoryResolution::Minute);
        let acc = self
            .open
            .entry((server, name.to_owned()))
            .or_insert_with(|| Acc::new(b));
        let closed = if acc.bucket == b {
            None
        } else if acc.bucket < b {
            let done = acc.point();
            *acc = Acc::new(b);
            Some(done)
        } else {
            // A sample from the past (clock change): ignored.
            return None;
        };
        acc.add(m);
        closed
    }

    /// Closes the minutes of `server` (every server with `None`) that ended before `now`.
    pub fn flush(
        &mut self,
        server: Option<ServerId>,
        now: Timestamp,
    ) -> Vec<(ServerId, String, MetricsPoint)> {
        let current = bucket(now, HistoryResolution::Minute);
        let done: Vec<(ServerId, String)> = self
            .open
            .iter()
            .filter(|((s, _), acc)| server.is_none_or(|x| x == *s) && acc.bucket < current)
            .map(|(k, _)| k.clone())
            .collect();
        done.into_iter()
            .filter_map(|key| {
                let acc = self.open.remove(&key)?;
                (acc.n > 0).then(|| (key.0, key.1, acc.point()))
            })
            .collect()
    }
}

/// The SQLite history (`container_metrics`).
#[derive(Debug)]
pub struct SqliteMetricsHistory {
    db: Database,
    acc: Mutex<MinuteAccumulator>,
    last_purge: Mutex<Option<Timestamp>>,
}

const UPSERT: &str = "INSERT INTO container_metrics
    (server_id, container_name, resolution, bucket, samples, cpu_avg, cpu_max, mem_avg, mem_max,
     mem_limit, net_rx, net_tx, block_read, block_write)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    ON CONFLICT (server_id, container_name, resolution, bucket) DO UPDATE SET
     cpu_avg = (cpu_avg * samples + excluded.cpu_avg * excluded.samples) / (samples + excluded.samples),
     cpu_max = MAX(cpu_max, excluded.cpu_max),
     mem_avg = (mem_avg * samples + excluded.mem_avg * excluded.samples) / (samples + excluded.samples),
     mem_max = MAX(mem_max, excluded.mem_max),
     mem_limit = COALESCE(excluded.mem_limit, mem_limit),
     net_rx = (net_rx * samples + excluded.net_rx * excluded.samples) / (samples + excluded.samples),
     net_tx = (net_tx * samples + excluded.net_tx * excluded.samples) / (samples + excluded.samples),
     block_read = (block_read * samples + excluded.block_read * excluded.samples) / (samples + excluded.samples),
     block_write = (block_write * samples + excluded.block_write * excluded.samples) / (samples + excluded.samples),
     samples = samples + excluded.samples";

type Row = (
    i64,
    i64,
    f64,
    f64,
    f64,
    f64,
    Option<i64>,
    f64,
    f64,
    f64,
    f64,
);

impl SqliteMetricsHistory {
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self {
            db,
            acc: Mutex::default(),
            last_purge: Mutex::default(),
        }
    }

    fn lock_acc(&self) -> std::sync::MutexGuard<'_, MinuteAccumulator> {
        self.acc
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Writes closed minutes and merges them into their hours (one transaction).
    pub async fn store(
        &self,
        points: Vec<(ServerId, String, MetricsPoint)>,
    ) -> Result<(), RepoError> {
        if points.is_empty() {
            return Ok(());
        }
        write(&self.db, move |c| {
            Box::pin(async move {
                for (server, name, p) in &points {
                    for resolution in [HistoryResolution::Minute, HistoryResolution::Hour] {
                        sqlx::query(UPSERT)
                            .bind(server.to_string())
                            .bind(name)
                            .bind(resolution.as_str())
                            .bind(bucket(p.at, resolution))
                            .bind(i64::from(p.samples))
                            .bind(p.cpu_avg)
                            .bind(p.cpu_max)
                            .bind(p.memory_avg)
                            .bind(p.memory_max)
                            .bind(p.memory_limit.and_then(|l| i64::try_from(l).ok()))
                            .bind(p.net_rx)
                            .bind(p.net_tx)
                            .bind(p.block_read)
                            .bind(p.block_write)
                            .execute(&mut *c)
                            .await
                            .map_err(db_err)?;
                    }
                }
                Ok(())
            })
        })
        .await
    }

    /// Adds samples (closing the minutes they leave behind).
    pub async fn add(
        &self,
        server: ServerId,
        samples: &[(String, ContainerMetricsDto)],
        at: Timestamp,
    ) -> Result<(), RepoError> {
        let closed: Vec<_> = {
            let mut acc = self.lock_acc();
            samples
                .iter()
                .filter_map(|(name, m)| {
                    acc.add(server, name, m, at)
                        .map(|p| (server, name.clone(), p))
                })
                .collect()
        };
        self.store(closed).await?;
        let due = {
            let mut last = self
                .last_purge
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let due = last.is_none_or(|t| at - t >= SignedDuration::from_hours(1));
            if due {
                *last = Some(at);
            }
            due
        };
        if due {
            self.purge(at).await?;
        }
        Ok(())
    }

    /// Closes the minutes that ended before `now` (`None`: of every server).
    pub async fn close_minutes(
        &self,
        server: Option<ServerId>,
        now: Timestamp,
    ) -> Result<(), RepoError> {
        let closed = self.lock_acc().flush(server, now);
        self.store(closed).await
    }

    /// Deletes minutes older than 24 h and hours older than 30 days.
    pub async fn purge(&self, now: Timestamp) -> Result<u64, RepoError> {
        write(&self.db, move |c| {
            Box::pin(async move {
                let mut deleted = 0;
                for resolution in [HistoryResolution::Minute, HistoryResolution::Hour] {
                    deleted += sqlx::query(
                        "DELETE FROM container_metrics WHERE resolution = ? AND bucket < ?",
                    )
                    .bind(resolution.as_str())
                    .bind(bucket(now - resolution.keep(), resolution))
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?
                    .rows_affected();
                }
                Ok(deleted)
            })
        })
        .await
    }
}

#[async_trait]
impl MetricsRecorder for SqliteMetricsHistory {
    async fn record(
        &self,
        server: ServerId,
        samples: Vec<(String, ContainerMetricsDto)>,
        at: Timestamp,
    ) {
        if let Err(e) = self.add(server, &samples, at).await {
            tracing::warn!(server_id = %server, error = %e, "metrics history not stored");
        }
    }

    async fn flush(&self, server: ServerId, now: Timestamp) {
        if let Err(e) = self.close_minutes(Some(server), now).await {
            tracing::warn!(server_id = %server, error = %e, "metrics history not flushed");
        }
    }
}

#[async_trait]
impl MetricsHistoryReader for SqliteMetricsHistory {
    async fn points(
        &self,
        server: ServerId,
        container: &str,
        resolution: HistoryResolution,
        from: Timestamp,
    ) -> Result<Vec<MetricsPoint>, RepoError> {
        let name = container.to_owned();
        let rows: Vec<Row> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT bucket, samples, cpu_avg, cpu_max, mem_avg, mem_max, mem_limit, net_rx,
                            net_tx, block_read, block_write
                     FROM container_metrics
                     WHERE server_id = ? AND container_name = ? AND resolution = ? AND bucket >= ?
                     ORDER BY bucket",
                )
                .bind(server.to_string())
                .bind(name)
                .bind(resolution.as_str())
                .bind(bucket(from, resolution))
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(b, n, cpu_avg, cpu_max, mem_avg, mem_max, limit, rx, tx, br, bw)| MetricsPoint {
                    at: arka_time::from_unix_seconds(b).unwrap_or_default(),
                    samples: u32::try_from(n).unwrap_or(u32::MAX),
                    cpu_avg,
                    cpu_max,
                    memory_avg: mem_avg,
                    memory_max: mem_max,
                    memory_limit: limit.and_then(|l| u64::try_from(l).ok()),
                    net_rx: rx,
                    net_tx: tx,
                    block_read: br,
                    block_write: bw,
                },
            )
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(cpu: f64, mem: u64) -> ContainerMetricsDto {
        ContainerMetricsDto {
            id: "x".into(),
            cpu_percent: cpu,
            memory_bytes: mem,
            memory_limit_bytes: Some(4096),
            net_rx_bps: cpu * 10.0,
            net_tx_bps: 0.0,
            block_read_bps: 0.0,
            block_write_bps: 0.0,
        }
    }

    #[test]
    fn samples_close_into_minute_points() {
        let server = ServerId::new();
        let t0 = arka_time::from_unix_seconds(1_800_000_000).unwrap();
        let mut acc = MinuteAccumulator::default();
        assert!(acc.add(server, "db", &m(10.0, 100), t0).is_none());
        assert!(
            acc.add(
                server,
                "db",
                &m(30.0, 300),
                t0 + SignedDuration::from_secs(30)
            )
            .is_none()
        );
        let p = acc
            .add(
                server,
                "db",
                &m(50.0, 500),
                t0 + SignedDuration::from_secs(61),
            )
            .unwrap();
        assert_eq!(p.at, t0);
        assert_eq!(p.samples, 2);
        assert!((p.cpu_avg - 20.0).abs() < 1e-9);
        assert!((p.cpu_max - 30.0).abs() < 1e-9);
        assert!((p.memory_max - 300.0).abs() < 1e-9);
        assert!((p.net_rx - 200.0).abs() < 1e-9);
        assert_eq!(p.memory_limit, Some(4096));
        // The open minute closes only once it ended.
        assert!(
            acc.flush(None, t0 + SignedDuration::from_secs(90))
                .is_empty()
        );
        let flushed = acc.flush(Some(server), t0 + SignedDuration::from_secs(121));
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].2.samples, 1);
        assert_eq!(
            bucket(
                t0 + SignedDuration::from_secs(59),
                HistoryResolution::Minute
            ),
            t0.as_second()
        );
    }
}
