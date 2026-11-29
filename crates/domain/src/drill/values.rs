//! Value objects of the restore drills (SDD §10.11).

use std::fmt;
use std::str::FromStr;

use crate::shared::DomainError;

/// Who asked for the drill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrillTrigger {
    /// The periodic drill (every 30 days per task by default, in the quiet hours).
    Scheduled,
    /// "Probar restauración" on a version of the Registro.
    Manual,
}

impl DrillTrigger {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Manual => "manual",
        }
    }
}

impl FromStr for DrillTrigger {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "scheduled" => Ok(Self::Scheduled),
            "manual" => Ok(Self::Manual),
            other => Err(DomainError::invalid(
                "drill_trigger",
                format!("unknown: {other}"),
            )),
        }
    }
}

/// How the version was restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrillMethod {
    /// The dump converted to a temporary SQLite (the data explorer's converter), with the
    /// rows of every table compared with the index.
    Sqlite,
    /// The dump really restored into `arka_drill_<id>` on the test server, counted and
    /// dropped.
    TestServer,
    /// A sample of the files extracted to a temporary folder, each SHA-256 compared with
    /// the index.
    FileSample,
    /// Every entry of the zip read to its end (its CRC): the reduced check of the versions
    /// without an index, or of engines without a converter.
    Archive,
}

impl DrillMethod {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::TestServer => "testServer",
            Self::FileSample => "fileSample",
            Self::Archive => "archive",
        }
    }
}

impl FromStr for DrillMethod {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [
            Self::Sqlite,
            Self::TestServer,
            Self::FileSample,
            Self::Archive,
        ]
        .into_iter()
        .find(|m| m.as_str() == s)
        .ok_or_else(|| DomainError::invalid("drill_method", format!("unknown: {s}")))
    }
}

/// Why a drill did not test anything (not a failure of the copy: no critical alert).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrillSkipReason {
    /// The version is kept only encrypted and its destination is locked: the drill needs
    /// the password (SDD §16.1).
    DestinationLocked,
    /// Not enough free space in the staging area for the temporary restore.
    InsufficientSpace,
    /// The version is no longer available (deleted, damaged or its destination absent).
    VersionUnavailable,
}

impl DrillSkipReason {
    pub const ALL: [Self; 3] = [
        Self::DestinationLocked,
        Self::InsufficientSpace,
        Self::VersionUnavailable,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DestinationLocked => "destinationLocked",
            Self::InsufficientSpace => "insufficientSpace",
            Self::VersionUnavailable => "versionUnavailable",
        }
    }
}

impl FromStr for DrillSkipReason {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or_else(|| DomainError::invalid("drill_skip_reason", format!("unknown: {s}")))
    }
}

/// What a drill concluded.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DrillOutcome {
    /// The version was restored and matches its index.
    Passed,
    /// The version could not be restored, or what was restored does not match.
    Failed { reason: String },
    /// Nothing was tested (see [`DrillSkipReason`]).
    Skipped { reason: DrillSkipReason },
}

impl DrillOutcome {
    /// `passed`, `failed` or `skipped`.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed { .. } => "failed",
            Self::Skipped { .. } => "skipped",
        }
    }

    #[must_use]
    pub const fn is_passed(&self) -> bool {
        matches!(self, Self::Passed)
    }

    #[must_use]
    pub const fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    #[must_use]
    pub const fn is_skipped(&self) -> bool {
        matches!(self, Self::Skipped { .. })
    }

    /// Rebuilds an outcome from its stored parts (`kind`, the failure reason or the skip
    /// reason).
    pub fn from_parts(kind: &str, detail: Option<&str>) -> Result<Self, DomainError> {
        match kind {
            "passed" => Ok(Self::Passed),
            "failed" => Ok(Self::Failed {
                reason: detail.unwrap_or_default().to_owned(),
            }),
            "skipped" => Ok(Self::Skipped {
                reason: detail.unwrap_or_default().parse()?,
            }),
            other => Err(DomainError::invalid(
                "drill_outcome",
                format!("unknown: {other}"),
            )),
        }
    }

    /// The failure reason or the skip reason (`None` when it passed).
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Passed => None,
            Self::Failed { reason } => Some(reason.clone()),
            Self::Skipped { reason } => Some(reason.as_str().to_owned()),
        }
    }
}

impl fmt::Display for DrillOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_roundtrip() {
        for m in [
            DrillMethod::Sqlite,
            DrillMethod::TestServer,
            DrillMethod::FileSample,
            DrillMethod::Archive,
        ] {
            assert_eq!(m.as_str().parse::<DrillMethod>().unwrap(), m);
        }
        for r in DrillSkipReason::ALL {
            assert_eq!(r.as_str().parse::<DrillSkipReason>().unwrap(), r);
        }
        for t in [DrillTrigger::Scheduled, DrillTrigger::Manual] {
            assert_eq!(t.as_str().parse::<DrillTrigger>().unwrap(), t);
        }
        assert!("nope".parse::<DrillMethod>().is_err());
    }

    #[test]
    fn outcome_parts_roundtrip() {
        let outcomes = [
            DrillOutcome::Passed,
            DrillOutcome::Failed {
                reason: "La tabla `orders` tiene 3 filas y la copia tenía 4".into(),
            },
            DrillOutcome::Skipped {
                reason: DrillSkipReason::DestinationLocked,
            },
        ];
        for o in outcomes {
            let back = DrillOutcome::from_parts(o.kind(), o.detail().as_deref()).unwrap();
            assert_eq!(back, o);
        }
        assert!(DrillOutcome::from_parts("weird", None).is_err());
        assert!(DrillOutcome::from_parts("skipped", Some("weird")).is_err());
    }
}
