//! Include/exclude file patterns.

use std::fmt;
use std::hash::{Hash, Hasher};

use crate::shared::DomainError;

/// A validated glob pattern (`**/*.log`), relative to the source root.
#[derive(Debug, Clone)]
pub struct Glob {
    pattern: String,
    compiled: globset::Glob,
}

impl Glob {
    pub fn new(pattern: impl AsRef<str>) -> Result<Self, DomainError> {
        let pattern = pattern.as_ref().trim();
        if pattern.is_empty() {
            return Err(DomainError::invalid("glob", "must not be empty"));
        }
        let compiled = globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(|e| DomainError::invalid("glob", e.to_string()))?;
        Ok(Self {
            pattern: pattern.to_owned(),
            compiled,
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    /// Matches a path relative to the source root (`/`-separated).
    #[must_use]
    pub fn is_match(&self, relative_path: &str) -> bool {
        self.compiled.compile_matcher().is_match(relative_path)
    }

    /// The compiled glob, to build a `globset::GlobSet` in the adapters.
    #[must_use]
    pub const fn compiled(&self) -> &globset::Glob {
        &self.compiled
    }
}

impl PartialEq for Glob {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
    }
}

impl Eq for Glob {}

impl Hash for Glob {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pattern.hash(state);
    }
}

impl fmt::Display for Glob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.pattern)
    }
}

impl TryFrom<&str> for Glob {
    type Error = DomainError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_matches() {
        let g = Glob::new("**/*.log").unwrap();
        assert!(g.is_match("var/log/app.log"));
        assert!(!g.is_match("var/log/app.txt"));
        assert!(Glob::new("a[").is_err());
        assert!(Glob::new("  ").is_err());
    }
}
