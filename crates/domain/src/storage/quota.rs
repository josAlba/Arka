//! The maximum space Arka may use in a destination (SDD §6.11.3).

use crate::shared::{ByteSize, DomainError};

/// What happens when the copies of Arka reach the maximum space of a destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum QuotaPolicy {
    /// Default: after the retention of each plan, free the oldest copies of the destination
    /// that the retention safeguards allow (pinned, newest of each plan, `min_keep`, the
    /// primary copy with pending copies elsewhere are never freed).
    #[default]
    FreeOldest,
    /// Delete nothing beyond the retention: stop storing there and warn.
    StopAndWarn,
}

impl QuotaPolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FreeOldest => "freeOldest",
            Self::StopAndWarn => "stopAndWarn",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw {
            "freeOldest" => Ok(Self::FreeOldest),
            "stopAndWarn" => Ok(Self::StopAndWarn),
            other => Err(DomainError::invalid(
                "quota_policy",
                format!("unknown policy '{other}'"),
            )),
        }
    }
}

/// The maximum space of a destination: only the copies of Arka count (their files, the
/// `.sha256` and the sidecar indexes), never the rest of the disk.
///
/// Invariants: `max` ≥ 1 GB; `warn_at_percent` in `1..=100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DestinationQuota {
    max: ByteSize,
    when_full: QuotaPolicy,
    warn_at_percent: u8,
}

impl DestinationQuota {
    /// The smallest maximum (1 GB).
    pub const MIN: ByteSize = ByteSize::new(1_000_000_000);
    /// Warn at this percentage by default.
    pub const DEFAULT_WARN_AT: u8 = 90;

    pub fn new(
        max: ByteSize,
        when_full: QuotaPolicy,
        warn_at_percent: u8,
    ) -> Result<Self, DomainError> {
        if max < Self::MIN {
            return Err(DomainError::invalid(
                "quota",
                "the maximum is at least 1 GB",
            ));
        }
        if !(1..=100).contains(&warn_at_percent) {
            return Err(DomainError::invalid(
                "quota",
                "the warning is between 1 and 100 %",
            ));
        }
        Ok(Self {
            max,
            when_full,
            warn_at_percent,
        })
    }

    #[must_use]
    pub const fn max(&self) -> ByteSize {
        self.max
    }

    #[must_use]
    pub const fn when_full(&self) -> QuotaPolicy {
        self.when_full
    }

    #[must_use]
    pub const fn warn_at_percent(&self) -> u8 {
        self.warn_at_percent
    }

    /// The bytes from which the destination is `Low` ("Usando 462 de 500 GB").
    #[must_use]
    pub const fn warn_at(&self) -> ByteSize {
        ByteSize::new(self.max.bytes() / 100 * self.warn_at_percent as u64)
    }

    /// What is left of the quota with `used` bytes (zero when over it).
    #[must_use]
    pub const fn left(&self, used: ByteSize) -> ByteSize {
        self.max.saturating_sub(used)
    }

    /// `used` is over the maximum.
    #[must_use]
    pub fn is_exceeded(&self, used: ByteSize) -> bool {
        used > self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_the_maximum_and_the_warning() {
        assert!(
            DestinationQuota::new(ByteSize::new(999_999_999), QuotaPolicy::FreeOldest, 90).is_err()
        );
        assert!(DestinationQuota::new(DestinationQuota::MIN, QuotaPolicy::FreeOldest, 0).is_err());
        assert!(
            DestinationQuota::new(DestinationQuota::MIN, QuotaPolicy::FreeOldest, 101).is_err()
        );
        let q = DestinationQuota::new(ByteSize::new(500_000_000_000), QuotaPolicy::StopAndWarn, 90)
            .unwrap();
        assert_eq!(q.warn_at(), ByteSize::new(450_000_000_000));
        assert_eq!(
            q.left(ByteSize::new(462_000_000_000)),
            ByteSize::new(38_000_000_000)
        );
        assert_eq!(q.left(ByteSize::new(600_000_000_000)), ByteSize::ZERO);
        assert!(q.is_exceeded(ByteSize::new(500_000_000_001)));
        assert!(!q.is_exceeded(ByteSize::new(500_000_000_000)));
    }

    #[test]
    fn policy_roundtrip() {
        for p in [QuotaPolicy::FreeOldest, QuotaPolicy::StopAndWarn] {
            assert_eq!(QuotaPolicy::parse(p.as_str()), Ok(p));
        }
        assert!(QuotaPolicy::parse("x").is_err());
    }
}
