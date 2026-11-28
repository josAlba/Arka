//! Why a version was deleted.

use std::fmt;

use crate::shared::DestinationId;

/// Which retention step decided the deletion (SDD §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetentionRule {
    /// Not kept by any `keep_*`/GFS rule (step 3).
    KeepRules,
    /// Deleted to fit `max_total_size` (step 4).
    MaxTotalSize,
    /// Freed to fit the maximum space of the destination (SDD §6.11.3, `FreeOldest`).
    DestinationQuota,
}

impl RetentionRule {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeepRules => "keep_rules",
            Self::MaxTotalSize => "max_total_size",
            Self::DestinationQuota => "destination_quota",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "keep_rules" => Some(Self::KeepRules),
            "max_total_size" => Some(Self::MaxTotalSize),
            "destination_quota" => Some(Self::DestinationQuota),
            _ => None,
        }
    }
}

/// Why a version is in `Deleted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeletionReason {
    Retention {
        rule: RetentionRule,
    },
    /// `DeleteVersion` command.
    Manual,
    /// The file disappeared from the repository.
    MissingOnDisk,
    /// The copy was moved to another destination (SDD §6.11.2): deleted from the source only
    /// once verified in `to`.
    Transferred {
        to: DestinationId,
    },
}

impl DeletionReason {
    /// Stable kind: `retention:keep_rules`, `retention:max_total_size`,
    /// `retention:destination_quota`, `manual`, `missing_on_disk`, `transferred` (without the
    /// destination: see [`Self::code`] for the stored form).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Retention {
                rule: RetentionRule::KeepRules,
            } => "retention:keep_rules",
            Self::Retention {
                rule: RetentionRule::MaxTotalSize,
            } => "retention:max_total_size",
            Self::Retention {
                rule: RetentionRule::DestinationQuota,
            } => "retention:destination_quota",
            Self::Manual => "manual",
            Self::MissingOnDisk => "missing_on_disk",
            Self::Transferred { .. } => "transferred",
        }
    }

    /// The stored form: [`Self::as_str`], plus the destination of a transfer
    /// (`transferred:<uuid>`).
    #[must_use]
    pub fn code(self) -> String {
        match self {
            Self::Transferred { to } => format!("transferred:{to}"),
            other => other.as_str().to_owned(),
        }
    }

    /// Inverse of [`Self::code`] (and of [`Self::as_str`] for every reason but a transfer).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "manual" => Some(Self::Manual),
            "missing_on_disk" => Some(Self::MissingOnDisk),
            other => {
                if let Some(to) = other.strip_prefix("transferred:") {
                    return to.parse().ok().map(|to| Self::Transferred { to });
                }
                other
                    .strip_prefix("retention:")
                    .and_then(RetentionRule::parse)
                    .map(|rule| Self::Retention { rule })
            }
        }
    }
}

impl fmt::Display for DeletionReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for reason in [
            DeletionReason::Manual,
            DeletionReason::MissingOnDisk,
            DeletionReason::Retention {
                rule: RetentionRule::KeepRules,
            },
            DeletionReason::Retention {
                rule: RetentionRule::MaxTotalSize,
            },
            DeletionReason::Retention {
                rule: RetentionRule::DestinationQuota,
            },
            DeletionReason::Transferred {
                to: DestinationId::new(),
            },
        ] {
            assert_eq!(DeletionReason::parse(&reason.code()), Some(reason));
        }
        assert_eq!(DeletionReason::parse("nope"), None);
        assert_eq!(DeletionReason::parse("transferred"), None);
    }
}
