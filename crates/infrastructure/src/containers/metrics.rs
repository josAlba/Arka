//! Container metrics: telemetry, never domain (SDD §10.5). The rates come from two
//! consecutive samples of our own; the last 10 minutes of each container stay in memory for
//! the sparklines. Only their aggregates are stored ([`super::history`], phase 3).

use std::collections::{HashMap, VecDeque};

use arka_application::containers::dto::{ContainerMetricsDto, MetricsSeriesDto};
use arka_application::containers::ports::{CpuReading, RawContainerStats};
use arka_application::dto::timestamp;
use arka_domain::containers::ContainerId;
use arka_time::{SignedDuration, Timestamp};

/// How long the samples are kept.
pub const WINDOW: SignedDuration = SignedDuration::from_mins(10);

/// The rates between two samples (`None` for the first one of a container).
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn rates(
    id: &ContainerId,
    previous: Option<&RawContainerStats>,
    current: &RawContainerStats,
) -> Option<ContainerMetricsDto> {
    let per_second = |now: u64, before: u64, seconds: f64| {
        if seconds > 0.0 {
            now.saturating_sub(before) as f64 / seconds
        } else {
            0.0
        }
    };
    let cpu_percent = match (previous.map(|p| p.cpu), current.cpu) {
        (_, CpuReading::Percent(p)) => p,
        (
            Some(CpuReading::Counters {
                total: t0,
                system: s0,
                ..
            }),
            CpuReading::Counters {
                total,
                system,
                online_cpus,
            },
        ) => {
            let cpu = total.saturating_sub(t0) as f64;
            let sys = system.saturating_sub(s0) as f64;
            if sys > 0.0 {
                cpu / sys * f64::from(online_cpus.max(1)) * 100.0
            } else {
                0.0
            }
        }
        // Counters need the previous sample.
        (_, CpuReading::Counters { .. }) => return None,
    };
    let (rx, tx, br, bw) = match previous {
        Some(p) => {
            let seconds = (current.read_at - p.read_at).as_millis() as f64 / 1000.0;
            (
                per_second(current.net_rx, p.net_rx, seconds),
                per_second(current.net_tx, p.net_tx, seconds),
                per_second(current.block_read, p.block_read, seconds),
                per_second(current.block_write, p.block_write, seconds),
            )
        }
        None => (0.0, 0.0, 0.0, 0.0),
    };
    Some(ContainerMetricsDto {
        id: id.to_string(),
        cpu_percent: if cpu_percent.is_finite() {
            cpu_percent.max(0.0)
        } else {
            0.0
        },
        memory_bytes: current.memory_used,
        memory_limit_bytes: current.memory_limit,
        net_rx_bps: rx,
        net_tx_bps: tx,
        block_read_bps: br,
        block_write_bps: bw,
    })
}

/// The last samples of the containers of one server.
#[derive(Debug, Default)]
pub struct MetricsWindow {
    raw: HashMap<ContainerId, RawContainerStats>,
    series: HashMap<ContainerId, VecDeque<(Timestamp, ContainerMetricsDto)>>,
}

impl MetricsWindow {
    /// Records a raw sample; returns its rates when there is a previous one.
    pub fn record(
        &mut self,
        id: &ContainerId,
        stats: RawContainerStats,
        now: Timestamp,
    ) -> Option<ContainerMetricsDto> {
        let metrics = rates(id, self.raw.get(id), &stats);
        self.raw.insert(id.clone(), stats);
        if let Some(m) = &metrics {
            let series = self.series.entry(id.clone()).or_default();
            series.push_back((now, m.clone()));
            while series.front().is_some_and(|(t, _)| now - *t > WINDOW) {
                series.pop_front();
            }
        }
        metrics
    }

    /// Forgets the containers that are gone or not running.
    pub fn retain(&mut self, alive: &[ContainerId]) {
        self.raw.retain(|id, _| alive.contains(id));
        self.series.retain(|id, _| alive.contains(id));
    }

    /// The last 10 minutes of every container.
    #[must_use]
    pub fn series(&self) -> Vec<MetricsSeriesDto> {
        let mut out: Vec<_> = self
            .series
            .iter()
            .map(|(id, s)| MetricsSeriesDto {
                id: id.to_string(),
                sampled_at: s.iter().map(|(t, _)| timestamp(*t)).collect(),
                samples: s.iter().map(|(_, m)| m.clone()).collect(),
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(at: i64, total: u64, system: u64, rx: u64) -> RawContainerStats {
        RawContainerStats {
            read_at: arka_time::from_unix_seconds(at).unwrap(),
            cpu: CpuReading::Counters {
                total,
                system,
                online_cpus: 4,
            },
            memory_used: 1024,
            memory_limit: Some(4096),
            net_rx: rx,
            net_tx: 0,
            block_read: 0,
            block_write: 0,
        }
    }

    #[test]
    fn cpu_and_rates_from_two_samples() {
        let id = ContainerId::new("b".repeat(64)).unwrap();
        let mut window = MetricsWindow::default();
        let t0 = arka_time::from_unix_seconds(1_000).unwrap();
        assert!(window.record(&id, raw(1_000, 100, 1_000, 0), t0).is_none());
        let m = window
            .record(
                &id,
                raw(1_002, 150, 1_200, 4_000),
                t0 + SignedDuration::from_secs(2),
            )
            .unwrap();
        // 50 / 200 × 4 CPUs × 100.
        assert!((m.cpu_percent - 100.0).abs() < 1e-9);
        assert!((m.net_rx_bps - 2_000.0).abs() < 1e-9);
        // The window keeps 10 minutes.
        window.record(
            &id,
            raw(1_700, 200, 1_400, 4_000),
            t0 + SignedDuration::from_mins(11),
        );
        assert_eq!(window.series()[0].samples.len(), 1);
        window.retain(&[]);
        assert!(window.series().is_empty());
    }
}
