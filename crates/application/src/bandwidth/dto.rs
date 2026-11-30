//! DTOs of the bandwidth limits (SDD §10.17, §15): rates in bytes per second, days as a mask
//! (bit 0 = Monday … bit 6 = Sunday) and times as `HH:MM` in local time.

use arka_domain::DomainError;
use arka_domain::inventory::ServerBandwidth;
use arka_domain::shared::{BandwidthPolicy, BandwidthWindow, DaySet, RateLimit};
use chrono::NaiveTime;

/// A time window of a policy.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BandwidthWindowDto {
    /// Bit 0 = Monday … bit 6 = Sunday.
    pub days: u8,
    /// `HH:MM`, local time.
    pub from: String,
    /// `HH:MM`; earlier than `from` crosses midnight.
    pub to: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub upload: Option<u64>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub download: Option<u64>,
}

/// A bandwidth policy: base limits and windows (the first window that covers a moment wins).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BandwidthPolicyDto {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub upload: Option<u64>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub download: Option<u64>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub windows: Vec<BandwidthWindowDto>,
}

fn rate(raw: Option<u64>) -> Result<Option<RateLimit>, DomainError> {
    raw.map(RateLimit::new).transpose()
}

fn time(field: &'static str, raw: &str) -> Result<NaiveTime, DomainError> {
    NaiveTime::parse_from_str(raw, "%H:%M").map_err(|_| DomainError::InvalidValue {
        field,
        reason: format!("'{raw}' is not a time (HH:MM)"),
    })
}

fn hhmm(t: NaiveTime) -> String {
    t.format("%H:%M").to_string()
}

impl TryFrom<&BandwidthPolicyDto> for BandwidthPolicy {
    type Error = DomainError;

    fn try_from(dto: &BandwidthPolicyDto) -> Result<Self, Self::Error> {
        let windows = dto
            .windows
            .iter()
            .map(|w| {
                BandwidthWindow::new(
                    DaySet::from_mask(w.days)?,
                    time("from", &w.from)?,
                    time("to", &w.to)?,
                    rate(w.upload)?,
                    rate(w.download)?,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(rate(dto.upload)?, rate(dto.download)?, windows)
    }
}

impl From<&BandwidthPolicy> for BandwidthPolicyDto {
    fn from(p: &BandwidthPolicy) -> Self {
        Self {
            upload: p.upload().map(RateLimit::bytes_per_sec),
            download: p.download().map(RateLimit::bytes_per_sec),
            windows: p
                .windows()
                .iter()
                .map(|w| BandwidthWindowDto {
                    days: w.days().mask(),
                    from: hhmm(w.from()),
                    to: hhmm(w.to()),
                    upload: w.upload().map(RateLimit::bytes_per_sec),
                    download: w.download().map(RateLimit::bytes_per_sec),
                })
                .collect(),
        }
    }
}

/// A policy of the UI, `None` when it limits nothing.
pub(crate) fn policy_of(
    dto: Option<&BandwidthPolicyDto>,
) -> Result<Option<BandwidthPolicy>, DomainError> {
    Ok(dto
        .map(BandwidthPolicy::try_from)
        .transpose()?
        .filter(|p| !p.is_unlimited()))
}

/// The limits in force now (bytes per second; `None` = none).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BandwidthNowDto {
    pub upload: Option<u64>,
    pub download: Option<u64>,
}

/// The limit of a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DestinationBandwidthDto {
    pub destination_id: String,
    pub name: String,
    /// The destination goes through the network (local disks are never limited).
    pub limitable: bool,
    pub policy: Option<BandwidthPolicyDto>,
    pub now: BandwidthNowDto,
}

/// The limit of a server.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ServerBandwidthDto {
    pub server_id: String,
    pub name: String,
    /// It is not this computer (which is never limited).
    pub limitable: bool,
    pub policy: Option<BandwidthPolicyDto>,
    pub apply_to_databases: bool,
    pub now: BandwidthNowDto,
}

impl ServerBandwidthDto {
    pub(crate) fn policy_of(b: Option<&ServerBandwidth>) -> (Option<BandwidthPolicyDto>, bool) {
        b.map_or((None, false), |b| {
            (Some(b.policy().into()), b.applies_to_databases())
        })
    }
}

/// `GetBandwidth`: every limit, and the ones in force now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BandwidthDto {
    pub general: Option<BandwidthPolicyDto>,
    pub general_now: BandwidthNowDto,
    pub destinations: Vec<DestinationBandwidthDto>,
    pub servers: Vec<ServerBandwidthDto>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_policy_round_trips() {
        let dto = BandwidthPolicyDto {
            upload: None,
            download: Some(5_000_000),
            windows: vec![BandwidthWindowDto {
                days: 0b001_1111,
                from: "08:00".into(),
                to: "20:00".into(),
                upload: Some(1_000_000),
                download: None,
            }],
        };
        let policy = BandwidthPolicy::try_from(&dto).unwrap();
        assert_eq!(BandwidthPolicyDto::from(&policy), dto);
    }

    #[test]
    fn invalid_policies_are_rejected() {
        let bad_time = BandwidthPolicyDto {
            windows: vec![BandwidthWindowDto {
                days: 1,
                from: "8h".into(),
                to: "20:00".into(),
                upload: Some(1_000_000),
                download: None,
            }],
            ..Default::default()
        };
        assert!(BandwidthPolicy::try_from(&bad_time).is_err());
        let too_slow = BandwidthPolicyDto {
            upload: Some(1000),
            ..Default::default()
        };
        assert!(BandwidthPolicy::try_from(&too_slow).is_err());
        assert_eq!(
            policy_of(Some(&BandwidthPolicyDto::default())).unwrap(),
            None
        );
    }
}
