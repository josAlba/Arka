//! Why a version was deleted.

use std::fmt;

/// Which retention step decided the deletion (SDD §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetentionRule {
    /// Not kept by any `keep_*`/GFS rule (step 3).
    KeepRules,
    /// Deleted to fit `max_total_size` (step 4).
    MaxTotalSize,
}

impl RetentionRule {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeepRules => "keep_rules",
            Self::MaxTotalSize => "max_total_size",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "keep_rules" => Some(Self::KeepRules),
            "max_total_size" => Some(Self::MaxTotalSize),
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
}

impl DeletionReason {
    /// Stable code: `retention:keep_rules`, `retention:max_total_size`, `manual`,
    /// `missing_on_disk`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Retention {
                rule: RetentionRule::KeepRules,
            } => "retention:keep_rules",
            Self::Retention {
                rule: RetentionRule::MaxTotalSize,
            } => "retention:max_total_size",
            Self::Manual => "manual",
            Self::MissingOnDisk => "missing_on_disk",
        }
    }

    /// Inverse of [`Self::as_str`].
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "manual" => Some(Self::Manual),
            "missing_on_disk" => Some(Self::MissingOnDisk),
            other => other
                .strip_prefix("retention:")
                .and_then(RetentionRule::parse)
                .map(|rule| Self::Retention { rule }),
        }
    }
}

impl fmt::Display for DeletionReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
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
        ] {
            assert_eq!(DeletionReason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(DeletionReason::parse("nope"), None);
    }
}
