//! Retention policy (SDD §7.1).

use std::num::NonZeroU32;

use crate::shared::{ByteSize, DomainError};

/// Grandfather-father-son quotas: how many daily, weekly (ISO), monthly and yearly
/// versions are kept. Buckets are calendar periods of the time zone of the Mac (the one the
/// scheduler fires in), see [`crate::services::RetentionEvaluator::evaluate_in`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Gfs {
    daily: u32,
    weekly: u32,
    monthly: u32,
    yearly: u32,
}

impl Gfs {
    /// At least one quota must be non-zero.
    pub fn new(daily: u32, weekly: u32, monthly: u32, yearly: u32) -> Result<Self, DomainError> {
        if daily == 0 && weekly == 0 && monthly == 0 && yearly == 0 {
            return Err(DomainError::invalid(
                "gfs",
                "at least one quota must be > 0",
            ));
        }
        Ok(Self {
            daily,
            weekly,
            monthly,
            yearly,
        })
    }

    #[must_use]
    pub const fn daily(&self) -> u32 {
        self.daily
    }

    #[must_use]
    pub const fn weekly(&self) -> u32 {
        self.weekly
    }

    #[must_use]
    pub const fn monthly(&self) -> u32 {
        self.monthly
    }

    #[must_use]
    pub const fn yearly(&self) -> u32 {
        self.yearly
    }
}

/// Which versions of a plan are kept. See [`crate::services::RetentionEvaluator`] for the
/// exact semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RetentionPolicy {
    keep_last: Option<NonZeroU32>,
    keep_within_days: Option<NonZeroU32>,
    gfs: Option<Gfs>,
    max_total_size: Option<ByteSize>,
    min_keep: NonZeroU32,
}

const ONE: NonZeroU32 = NonZeroU32::MIN;

impl RetentionPolicy {
    /// `max_total_size`, when present, must be > 0.
    pub fn new(
        keep_last: Option<NonZeroU32>,
        keep_within_days: Option<NonZeroU32>,
        gfs: Option<Gfs>,
        max_total_size: Option<ByteSize>,
        min_keep: NonZeroU32,
    ) -> Result<Self, DomainError> {
        if max_total_size.is_some_and(ByteSize::is_zero) {
            return Err(DomainError::invalid("max_total_size", "must be > 0"));
        }
        Ok(Self {
            keep_last,
            keep_within_days,
            gfs,
            max_total_size,
            min_keep,
        })
    }

    /// Preset "Todo": never delete anything.
    #[must_use]
    pub const fn keep_all() -> Self {
        Self {
            keep_last: None,
            keep_within_days: None,
            gfs: None,
            max_total_size: None,
            min_keep: ONE,
        }
    }

    /// Keep the last `n` versions.
    #[must_use]
    pub const fn keep_last_n(n: NonZeroU32) -> Self {
        Self {
            keep_last: Some(n),
            ..Self::keep_all()
        }
    }

    /// Preset "Básico": the last 7 versions.
    #[must_use]
    pub const fn basic() -> Self {
        match NonZeroU32::new(7) {
            Some(n) => Self::keep_last_n(n),
            None => Self::keep_all(),
        }
    }

    /// Preset "Recomendado": GFS 7 daily · 4 weekly · 6 monthly · 1 yearly.
    #[must_use]
    pub const fn recommended() -> Self {
        Self {
            gfs: Some(Gfs {
                daily: 7,
                weekly: 4,
                monthly: 6,
                yearly: 1,
            }),
            ..Self::keep_all()
        }
    }

    /// Preset "Espacio limitado": the last 5 versions and at most 20 GiB.
    #[must_use]
    pub const fn limited_space() -> Self {
        Self {
            keep_last: NonZeroU32::new(5),
            max_total_size: Some(ByteSize::from_gib(20)),
            ..Self::keep_all()
        }
    }

    #[must_use]
    pub const fn keep_last(&self) -> Option<NonZeroU32> {
        self.keep_last
    }

    #[must_use]
    pub const fn keep_within_days(&self) -> Option<NonZeroU32> {
        self.keep_within_days
    }

    #[must_use]
    pub const fn gfs(&self) -> Option<Gfs> {
        self.gfs
    }

    #[must_use]
    pub const fn max_total_size(&self) -> Option<ByteSize> {
        self.max_total_size
    }

    #[must_use]
    pub const fn min_keep(&self) -> NonZeroU32 {
        self.min_keep
    }

    /// Whether any `keep_*` or GFS rule is defined.
    #[must_use]
    pub const fn has_keep_rules(&self) -> bool {
        self.keep_last.is_some() || self.keep_within_days.is_some() || self.gfs.is_some()
    }

    /// Whether the policy may delete anything at all.
    #[must_use]
    pub const fn may_delete(&self) -> bool {
        self.has_keep_rules() || self.max_total_size.is_some()
    }
}

impl Default for RetentionPolicy {
    /// "Recomendado" is the default preset of the wizard.
    fn default() -> Self {
        Self::recommended()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets() {
        assert!(!RetentionPolicy::keep_all().may_delete());
        assert_eq!(
            RetentionPolicy::basic().keep_last().map(NonZeroU32::get),
            Some(7)
        );
        assert_eq!(
            RetentionPolicy::recommended().gfs().map(|g| g.weekly()),
            Some(4)
        );
        let limited = RetentionPolicy::limited_space();
        assert_eq!(limited.keep_last().map(NonZeroU32::get), Some(5));
        assert_eq!(limited.max_total_size(), Some(ByteSize::from_gib(20)));
    }

    #[test]
    fn validation() {
        assert!(Gfs::new(0, 0, 0, 0).is_err());
        assert!(RetentionPolicy::new(None, None, None, Some(ByteSize::ZERO), ONE).is_err());
    }
}
