//! JSON of the space watch: the stored paths and policy of `space_watch` and the events of
//! the outbox (`DomainEvent::Space`).

use arka_application::ports::RepoError;
use arka_domain::ops::{
    LowSpacePolicy, Shortfall, SpaceEvent, SpaceLevel, SpacePath, SpaceReading, SpaceSubject,
    SpaceSubjectKind, SpaceThreshold, SpaceUnavailable, WatchedPath,
};
use arka_domain::shared::ByteSize;
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{parse, parse_opt_ts, parse_ts, ts, valid};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct PolicyJson {
    low_percent: u8,
    low_bytes: u64,
    critical_percent: u8,
    critical_bytes: u64,
}

impl From<LowSpacePolicy> for PolicyJson {
    fn from(p: LowSpacePolicy) -> Self {
        Self {
            low_percent: p.low().percent(),
            low_bytes: p.low().bytes().bytes(),
            critical_percent: p.critical().percent(),
            critical_bytes: p.critical().bytes().bytes(),
        }
    }
}

impl PolicyJson {
    pub(crate) fn into_domain(self) -> Result<LowSpacePolicy, RepoError> {
        valid(LowSpacePolicy::new(
            valid(SpaceThreshold::new(
                self.low_percent,
                ByteSize::new(self.low_bytes),
            ))?,
            valid(SpaceThreshold::new(
                self.critical_percent,
                ByteSize::new(self.critical_bytes),
            ))?,
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ShortfallJson {
    pub plan: String,
    pub plan_name: String,
    pub needed: u64,
    pub free: u64,
}

impl From<&Shortfall> for ShortfallJson {
    fn from(s: &Shortfall) -> Self {
        Self {
            plan: s.plan.to_string(),
            plan_name: s.plan_name.clone(),
            needed: s.needed.bytes(),
            free: s.free.bytes(),
        }
    }
}

impl ShortfallJson {
    pub(crate) fn into_domain(self) -> Result<Shortfall, RepoError> {
        Ok(Shortfall {
            plan: parse(&self.plan)?,
            plan_name: self.plan_name,
            needed: ByteSize::new(self.needed),
            free: ByteSize::new(self.free),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct UnavailableJson {
    pub code: String,
    #[serde(default)]
    pub message: Option<String>,
}

impl From<&SpaceUnavailable> for UnavailableJson {
    fn from(u: &SpaceUnavailable) -> Self {
        Self {
            code: u.code().to_owned(),
            message: u.message().map(str::to_owned),
        }
    }
}

/// One watched path.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PathJson {
    pub path: String,
    pub level: String,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub free: Option<u64>,
    #[serde(default)]
    pub shortfall: Option<ShortfallJson>,
    #[serde(default)]
    pub unavailable: Option<UnavailableJson>,
    #[serde(default)]
    pub measured_at: Option<String>,
}

impl From<&WatchedPath> for PathJson {
    fn from(p: &WatchedPath) -> Self {
        Self {
            path: p.path.to_string(),
            level: p.level.as_str().to_owned(),
            total: p.reading.and_then(|r| r.total()).map(ByteSize::bytes),
            free: p.reading.map(|r| r.free().bytes()),
            shortfall: p.shortfall.as_ref().map(ShortfallJson::from),
            unavailable: p.unavailable.as_ref().map(UnavailableJson::from),
            measured_at: p.measured_at.map(ts),
        }
    }
}

impl PathJson {
    pub(crate) fn into_domain(self) -> Result<WatchedPath, RepoError> {
        let reading = match self.free {
            Some(free) => Some(valid(SpaceReading::new(
                self.total.map(ByteSize::new),
                ByteSize::new(free),
            ))?),
            None => None,
        };
        Ok(WatchedPath {
            path: valid(SpacePath::new(&self.path))?,
            level: parse::<SpaceLevel>(&self.level)?,
            reading,
            unavailable: self
                .unavailable
                .map(|u| SpaceUnavailable::from_code(&u.code, u.message)),
            shortfall: self.shortfall.map(ShortfallJson::into_domain).transpose()?,
            measured_at: parse_opt_ts(self.measured_at.as_deref())?,
        })
    }
}

pub(crate) fn subject_from(kind: &str, id: &str) -> Result<SpaceSubject, RepoError> {
    valid(SpaceSubject::from_parts(
        parse::<SpaceSubjectKind>(kind)?,
        id,
    ))
}

/// Every space event (`kind` = its name).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
#[allow(clippy::enum_variant_names)] // the names of the domain events (`Space…`)
pub(crate) enum SpaceEventJson {
    SpaceObserved {
        subject_kind: String,
        subject_id: String,
        paths: Vec<PathJson>,
        occurred_at: String,
    },
    SpaceLevelChanged {
        subject_kind: String,
        subject_id: String,
        path: String,
        from: String,
        to: String,
        #[serde(default)]
        free: Option<u64>,
        #[serde(default)]
        total: Option<u64>,
        #[serde(default)]
        shortfall: Option<ShortfallJson>,
        occurred_at: String,
    },
    SpaceWatchChanged {
        subject_kind: String,
        subject_id: String,
        enabled: bool,
        #[serde(default)]
        policy: Option<PolicyJson>,
        occurred_at: String,
    },
}

impl From<&SpaceEvent> for SpaceEventJson {
    fn from(e: &SpaceEvent) -> Self {
        let kind = |s: &SpaceSubject| s.kind().as_str().to_owned();
        match e {
            SpaceEvent::SpaceObserved {
                subject,
                paths,
                occurred_at,
            } => Self::SpaceObserved {
                subject_kind: kind(subject),
                subject_id: subject.key(),
                paths: paths.iter().map(PathJson::from).collect(),
                occurred_at: ts(*occurred_at),
            },
            SpaceEvent::SpaceLevelChanged {
                subject,
                path,
                from,
                to,
                free,
                total,
                shortfall,
                occurred_at,
            } => Self::SpaceLevelChanged {
                subject_kind: kind(subject),
                subject_id: subject.key(),
                path: path.to_string(),
                from: from.as_str().to_owned(),
                to: to.as_str().to_owned(),
                free: free.map(ByteSize::bytes),
                total: total.map(ByteSize::bytes),
                shortfall: shortfall.as_ref().map(ShortfallJson::from),
                occurred_at: ts(*occurred_at),
            },
            SpaceEvent::SpaceWatchChanged {
                subject,
                enabled,
                policy,
                occurred_at,
            } => Self::SpaceWatchChanged {
                subject_kind: kind(subject),
                subject_id: subject.key(),
                enabled: *enabled,
                policy: policy.map(PolicyJson::from),
                occurred_at: ts(*occurred_at),
            },
        }
    }
}

impl SpaceEventJson {
    pub(crate) fn into_domain(self) -> Result<SpaceEvent, RepoError> {
        Ok(match self {
            Self::SpaceObserved {
                subject_kind,
                subject_id,
                paths,
                occurred_at,
            } => SpaceEvent::SpaceObserved {
                subject: subject_from(&subject_kind, &subject_id)?,
                paths: paths
                    .into_iter()
                    .map(PathJson::into_domain)
                    .collect::<Result<_, _>>()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::SpaceLevelChanged {
                subject_kind,
                subject_id,
                path,
                from,
                to,
                free,
                total,
                shortfall,
                occurred_at,
            } => SpaceEvent::SpaceLevelChanged {
                subject: subject_from(&subject_kind, &subject_id)?,
                path: valid(SpacePath::new(&path))?,
                from: parse(&from)?,
                to: parse(&to)?,
                free: free.map(ByteSize::new),
                total: total.map(ByteSize::new),
                shortfall: shortfall.map(ShortfallJson::into_domain).transpose()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::SpaceWatchChanged {
                subject_kind,
                subject_id,
                enabled,
                policy,
                occurred_at,
            } => SpaceEvent::SpaceWatchChanged {
                subject: subject_from(&subject_kind, &subject_id)?,
                enabled,
                policy: policy.map(PolicyJson::into_domain).transpose()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
        })
    }
}
