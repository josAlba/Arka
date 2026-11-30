//! JSON of the values of the incremental copies and of the bandwidth limits (ADR-013):
//! `versions.dedup_json`, `servers.bandwidth_json`, `destinations.bandwidth_json` and the
//! events that carry them.

use arka_application::ports::RepoError;
use arka_domain::catalog::{DedupStats, DedupStatsParts};
use arka_domain::inventory::ServerBandwidth;
use arka_domain::shared::{
    BandwidthPolicy, BandwidthWindow, ByteSize, DaySet, DedupKeyId, RateLimit,
};
use chrono::NaiveTime;
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{corrupt, parse, valid};

/// The statistics of a deduplicated version.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DedupStatsJson {
    logical_bytes: u64,
    new_raw_bytes: u64,
    new_stored_bytes: u64,
    reused_bytes: u64,
    files_read: u64,
    files_reused: u64,
    chunks_total: u64,
    chunks_new: u64,
    /// Hexadecimal (16 characters).
    key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
}

impl From<&DedupStats> for DedupStatsJson {
    fn from(stats: &DedupStats) -> Self {
        let p = stats.parts();
        Self {
            logical_bytes: p.logical_bytes.bytes(),
            new_raw_bytes: p.new_raw_bytes.bytes(),
            new_stored_bytes: p.new_stored_bytes.bytes(),
            reused_bytes: p.reused_bytes.bytes(),
            files_read: p.files_read,
            files_reused: p.files_reused,
            chunks_total: p.chunks_total,
            chunks_new: p.chunks_new,
            key: p.key.to_hex(),
            parent: p.parent.map(|v| v.to_string()),
        }
    }
}

impl DedupStatsJson {
    pub(crate) fn into_domain(self) -> Result<DedupStats, RepoError> {
        valid(DedupStats::new(DedupStatsParts {
            logical_bytes: ByteSize::new(self.logical_bytes),
            new_raw_bytes: ByteSize::new(self.new_raw_bytes),
            new_stored_bytes: ByteSize::new(self.new_stored_bytes),
            reused_bytes: ByteSize::new(self.reused_bytes),
            files_read: self.files_read,
            files_reused: self.files_reused,
            chunks_total: self.chunks_total,
            chunks_new: self.chunks_new,
            key: valid(DedupKeyId::from_hex(&self.key))?,
            parent: self.parent.as_deref().map(parse).transpose()?,
        }))
    }
}

/// `dedup_json` of a version (`None` = a zip).
pub(crate) fn dedup_to_db(stats: Option<&DedupStats>) -> Result<Option<String>, RepoError> {
    stats
        .map(|s| serde_json::to_string(&DedupStatsJson::from(s)).map_err(json))
        .transpose()
}

pub(crate) fn dedup_from_db(raw: Option<&str>) -> Result<Option<DedupStats>, RepoError> {
    raw.map(|r| {
        serde_json::from_str::<DedupStatsJson>(r)
            .map_err(json)?
            .into_domain()
    })
    .transpose()
}

fn json(e: serde_json::Error) -> RepoError {
    corrupt(format!("json: {e}"))
}

/// A time window of a bandwidth policy (times as `HH:MM`, days as a mask, Monday = bit 0).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WindowJson {
    days: u8,
    from: String,
    to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upload: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    download: Option<u64>,
}

/// A bandwidth policy (rates in bytes per second).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BandwidthJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upload: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    download: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    windows: Vec<WindowJson>,
}

fn rate(raw: Option<u64>) -> Result<Option<RateLimit>, RepoError> {
    raw.map(|r| valid(RateLimit::new(r))).transpose()
}

fn time(raw: &str) -> Result<NaiveTime, RepoError> {
    NaiveTime::parse_from_str(raw, "%H:%M").map_err(|e| corrupt(format!("time '{raw}': {e}")))
}

impl From<&BandwidthPolicy> for BandwidthJson {
    fn from(p: &BandwidthPolicy) -> Self {
        Self {
            upload: p.upload().map(RateLimit::bytes_per_sec),
            download: p.download().map(RateLimit::bytes_per_sec),
            windows: p
                .windows()
                .iter()
                .map(|w| WindowJson {
                    days: w.days().mask(),
                    from: w.from().format("%H:%M").to_string(),
                    to: w.to().format("%H:%M").to_string(),
                    upload: w.upload().map(RateLimit::bytes_per_sec),
                    download: w.download().map(RateLimit::bytes_per_sec),
                })
                .collect(),
        }
    }
}

impl BandwidthJson {
    pub(crate) fn into_domain(self) -> Result<BandwidthPolicy, RepoError> {
        let windows = self
            .windows
            .into_iter()
            .map(|w| {
                valid(BandwidthWindow::new(
                    valid(DaySet::from_mask(w.days))?,
                    time(&w.from)?,
                    time(&w.to)?,
                    rate(w.upload)?,
                    rate(w.download)?,
                ))
            })
            .collect::<Result<_, _>>()?;
        valid(BandwidthPolicy::new(
            rate(self.upload)?,
            rate(self.download)?,
            windows,
        ))
    }
}

/// The bandwidth limit of a server: a policy and whether it applies to the dumps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ServerBandwidthJson {
    #[serde(flatten)]
    policy: BandwidthJson,
    #[serde(default)]
    apply_to_databases: bool,
}

impl From<&ServerBandwidth> for ServerBandwidthJson {
    fn from(b: &ServerBandwidth) -> Self {
        Self {
            policy: b.policy().into(),
            apply_to_databases: b.applies_to_databases(),
        }
    }
}

impl ServerBandwidthJson {
    pub(crate) fn into_domain(self) -> Result<ServerBandwidth, RepoError> {
        Ok(ServerBandwidth::new(
            self.policy.into_domain()?,
            self.apply_to_databases,
        ))
    }
}

/// `destinations.bandwidth_json` (`None` = no limit).
pub(crate) fn bandwidth_to_db(p: Option<&BandwidthPolicy>) -> Result<Option<String>, RepoError> {
    p.map(|p| serde_json::to_string(&BandwidthJson::from(p)).map_err(json))
        .transpose()
}

pub(crate) fn bandwidth_from_db(raw: Option<&str>) -> Result<Option<BandwidthPolicy>, RepoError> {
    raw.map(|r| {
        serde_json::from_str::<BandwidthJson>(r)
            .map_err(json)?
            .into_domain()
    })
    .transpose()
}

/// `servers.bandwidth_json` (`None` = no limit).
pub(crate) fn server_bandwidth_to_db(
    b: Option<&ServerBandwidth>,
) -> Result<Option<String>, RepoError> {
    b.map(|b| serde_json::to_string(&ServerBandwidthJson::from(b)).map_err(json))
        .transpose()
}

pub(crate) fn server_bandwidth_from_db(
    raw: Option<&str>,
) -> Result<Option<ServerBandwidth>, RepoError> {
    raw.map(|r| {
        serde_json::from_str::<ServerBandwidthJson>(r)
            .map_err(json)?
            .into_domain()
    })
    .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bandwidth_and_stats_roundtrip() {
        let window = BandwidthWindow::new(
            DaySet::WEEKDAYS,
            NaiveTime::from_hms_opt(22, 0, 0).unwrap(),
            NaiveTime::from_hms_opt(6, 30, 0).unwrap(),
            Some(RateLimit::new(2_000_000).unwrap()),
            None,
        )
        .unwrap();
        let policy =
            BandwidthPolicy::new(None, Some(RateLimit::new(70_000).unwrap()), vec![window])
                .unwrap();
        let raw = bandwidth_to_db(Some(&policy)).unwrap();
        assert_eq!(
            bandwidth_from_db(raw.as_deref()).unwrap(),
            Some(policy.clone())
        );
        let server = ServerBandwidth::new(policy, true);
        let raw = server_bandwidth_to_db(Some(&server)).unwrap();
        assert_eq!(
            server_bandwidth_from_db(raw.as_deref()).unwrap(),
            Some(server)
        );
        assert_eq!(bandwidth_from_db(None).unwrap(), None);

        let stats = DedupStats::new(DedupStatsParts {
            logical_bytes: ByteSize::new(100),
            new_raw_bytes: ByteSize::new(10),
            new_stored_bytes: ByteSize::new(8),
            reused_bytes: ByteSize::new(90),
            files_read: 1,
            files_reused: 9,
            chunks_total: 10,
            chunks_new: 1,
            key: DedupKeyId::from_bytes([0xab; 8]),
            parent: Some(arka_domain::shared::VersionId::new()),
        })
        .unwrap();
        let raw = dedup_to_db(Some(&stats)).unwrap();
        assert_eq!(dedup_from_db(raw.as_deref()).unwrap(), Some(stats));
    }
}
