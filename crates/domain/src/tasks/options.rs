//! Backup options of a plan.

use std::time::Duration;

use super::conditions::RunConditions;
use super::hooks::PlanHooks;
use crate::shared::{DomainError, VersionFormat};

/// How often an incremental plan reads every file again, even the unchanged ones
/// (`full_read_every`, SDD §6.3.3): 1–365 days, 30 by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FullReadInterval(u16);

impl FullReadInterval {
    pub const DEFAULT: Self = Self(30);
    pub const MAX_DAYS: u16 = 365;

    pub fn new(days: u16) -> Result<Self, DomainError> {
        if !(1..=Self::MAX_DAYS).contains(&days) {
            return Err(DomainError::invalid(
                "full_read_every",
                "must be between 1 and 365 days",
            ));
        }
        Ok(Self(days))
    }

    #[must_use]
    pub const fn days(self) -> u16 {
        self.0
    }
}

impl Default for FullReadInterval {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Zip compression method.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CompressionMethod {
    #[default]
    Deflate,
    Zstd,
}

impl CompressionMethod {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Deflate => "deflate",
            Self::Zstd => "zstd",
        }
    }
}

/// Compression level `0..=9`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CompressionLevel(u8);

impl CompressionLevel {
    pub const DEFAULT: Self = Self(6);

    pub fn new(level: u8) -> Result<Self, DomainError> {
        if level > 9 {
            return Err(DomainError::invalid("compression_level", "must be 0..=9"));
        }
        Ok(Self(level))
    }

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for CompressionLevel {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TryFrom<u8> for CompressionLevel {
    type Error = DomainError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// How a plan produces its versions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BackupOptions {
    compression: CompressionMethod,
    level: CompressionLevel,
    connect_timeout: Duration,
    run_timeout: Option<Duration>,
    max_retries: u8,
    /// Scripts before and after the copy (SDD §10.12).
    hooks: PlanHooks,
    /// Run conditions of this task (SDD §10.13); `None`: the general ones of Ajustes.
    conditions: Option<RunConditions>,
    /// Backup mode (SDD §6.3.3): a zip per version or incremental deduplicated.
    format: VersionFormat,
    /// Only with `Dedup`: periodic full read (`None` = never).
    full_read_every: Option<FullReadInterval>,
}

impl BackupOptions {
    pub const MAX_RETRIES: u8 = 10;
    pub const MIN_CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
    pub const MAX_CONNECT_TIMEOUT: Duration = Duration::from_secs(300);
    pub const MIN_RUN_TIMEOUT: Duration = Duration::from_secs(60);

    /// `connect_timeout` in 1 s..=5 min, `run_timeout` (if any) ≥ 1 min and
    /// `max_retries` ≤ 10.
    pub fn new(
        compression: CompressionMethod,
        level: CompressionLevel,
        connect_timeout: Duration,
        run_timeout: Option<Duration>,
        max_retries: u8,
    ) -> Result<Self, DomainError> {
        if !(Self::MIN_CONNECT_TIMEOUT..=Self::MAX_CONNECT_TIMEOUT).contains(&connect_timeout) {
            return Err(DomainError::invalid(
                "connect_timeout",
                "must be between 1 s and 5 min",
            ));
        }
        if run_timeout.is_some_and(|t| t < Self::MIN_RUN_TIMEOUT) {
            return Err(DomainError::invalid(
                "run_timeout",
                "must be at least 1 min",
            ));
        }
        if max_retries > Self::MAX_RETRIES {
            return Err(DomainError::invalid("max_retries", "must be at most 10"));
        }
        Ok(Self {
            compression,
            level,
            connect_timeout,
            run_timeout,
            max_retries,
            hooks: PlanHooks::NONE,
            conditions: None,
            format: VersionFormat::Zip,
            full_read_every: None,
        })
    }

    /// The same options with this backup mode. `full_read_every` only goes with `Dedup`;
    /// with `Zip` it must be `None`. Whether the source accepts the mode is a rule of the
    /// plan (`DomainError::FormatNotSupportedBySource`).
    pub fn with_format(
        mut self,
        format: VersionFormat,
        full_read_every: Option<FullReadInterval>,
    ) -> Result<Self, DomainError> {
        if format == VersionFormat::Zip && full_read_every.is_some() {
            return Err(DomainError::invalid(
                "full_read_every",
                "only incremental plans read everything periodically",
            ));
        }
        self.format = format;
        self.full_read_every = full_read_every;
        Ok(self)
    }

    /// The backup mode (`Zip` by default).
    #[must_use]
    pub const fn format(&self) -> VersionFormat {
        self.format
    }

    /// How often an incremental plan reads every file again (`None` = never, or a zip
    /// plan).
    #[must_use]
    pub const fn full_read_every(&self) -> Option<FullReadInterval> {
        self.full_read_every
    }

    /// The same options with these scripts before and after the copy.
    #[must_use]
    pub fn with_hooks(mut self, hooks: PlanHooks) -> Self {
        self.hooks = hooks;
        self
    }

    /// The same options with these run conditions (`None`: the general ones).
    #[must_use]
    pub fn with_conditions(mut self, conditions: Option<RunConditions>) -> Self {
        self.conditions = conditions;
        self
    }

    /// Scripts before and after the copy.
    #[must_use]
    pub const fn hooks(&self) -> &PlanHooks {
        &self.hooks
    }

    /// The run conditions of this task (`None`: the general ones of Ajustes).
    #[must_use]
    pub const fn conditions(&self) -> Option<&RunConditions> {
        self.conditions.as_ref()
    }

    #[must_use]
    pub const fn compression(&self) -> CompressionMethod {
        self.compression
    }

    #[must_use]
    pub const fn level(&self) -> CompressionLevel {
        self.level
    }

    #[must_use]
    pub const fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    /// Maximum duration of a whole run; `None` means no limit.
    #[must_use]
    pub const fn run_timeout(&self) -> Option<Duration> {
        self.run_timeout
    }

    /// Extra attempts after a transient failure (0 = no retries).
    #[must_use]
    pub const fn max_retries(&self) -> u8 {
        self.max_retries
    }
}

impl Default for BackupOptions {
    /// Deflate level 6, 10 s connect timeout, no run timeout, 2 retries.
    fn default() -> Self {
        Self {
            compression: CompressionMethod::Deflate,
            level: CompressionLevel::DEFAULT,
            connect_timeout: Duration::from_secs(10),
            run_timeout: None,
            max_retries: 2,
            hooks: PlanHooks::NONE,
            conditions: None,
            format: VersionFormat::Zip,
            full_read_every: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_range() {
        assert!(CompressionLevel::new(9).is_ok());
        assert!(CompressionLevel::new(10).is_err());
    }

    #[test]
    fn options_validation() {
        let ok = BackupOptions::new(
            CompressionMethod::Zstd,
            CompressionLevel::new(3).unwrap(),
            Duration::from_secs(30),
            Some(Duration::from_secs(3600)),
            3,
        );
        assert!(ok.is_ok());
        let lvl = CompressionLevel::DEFAULT;
        let m = CompressionMethod::Deflate;
        assert!(BackupOptions::new(m, lvl, Duration::ZERO, None, 0).is_err());
        assert!(
            BackupOptions::new(
                m,
                lvl,
                Duration::from_secs(10),
                Some(Duration::from_secs(5)),
                0
            )
            .is_err()
        );
        assert!(BackupOptions::new(m, lvl, Duration::from_secs(10), None, 11).is_err());
    }

    #[test]
    fn format_defaults_to_zip_and_full_read_goes_with_dedup() {
        let options = BackupOptions::default();
        assert_eq!(options.format(), VersionFormat::Zip);
        assert_eq!(options.full_read_every(), None);
        let every = FullReadInterval::DEFAULT;
        assert!(
            options
                .clone()
                .with_format(VersionFormat::Zip, Some(every))
                .is_err()
        );
        let dedup = options
            .with_format(VersionFormat::Dedup, Some(every))
            .unwrap();
        assert_eq!(dedup.format(), VersionFormat::Dedup);
        assert_eq!(
            dedup.full_read_every().map(FullReadInterval::days),
            Some(30)
        );
        assert!(FullReadInterval::new(0).is_err());
        assert!(FullReadInterval::new(366).is_err());
    }
}
