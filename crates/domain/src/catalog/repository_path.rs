//! Path of a version file relative to the repository root.

use std::fmt;

use crate::shared::DomainError;
use crate::tasks::RepoSubdir;

/// Relative, `/`-separated path inside the repository (`web-01/db-shop/2026-11-26_031500.zip`).
/// No leading `/`, no empty, `.` or `..` segments.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepositoryPath(String);

impl RepositoryPath {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref();
        if raw.is_empty() || raw.starts_with('/') {
            return Err(DomainError::invalid(
                "repository_path",
                "must be relative and non-empty",
            ));
        }
        if raw.chars().any(|c| c.is_control() || c == '\\') {
            return Err(DomainError::invalid(
                "repository_path",
                "invalid characters",
            ));
        }
        if raw
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err(DomainError::invalid(
                "repository_path",
                "empty, '.' or '..' segments are not allowed",
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    /// `<repo_subdir>/<file_name>`.
    pub fn in_subdir(subdir: &RepoSubdir, file_name: &str) -> Result<Self, DomainError> {
        if file_name.contains('/') {
            return Err(DomainError::invalid(
                "repository_path",
                "file name must not contain '/'",
            ));
        }
        Self::new(format!("{subdir}/{file_name}"))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Last segment (`2026-11-26_031500.zip`).
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// The name of the copy encrypted with `age` in a destination that encrypts
    /// (`a.zip` → `a.zip.age`, SDD §12.1). Already sealed paths are returned as they are.
    #[must_use]
    pub fn sealed(&self) -> Self {
        if self.is_sealed() {
            self.clone()
        } else {
            Self(format!("{}{SEALED_SUFFIX}", self.0))
        }
    }

    /// The clear name of a sealed copy (`a.zip.age` → `a.zip`).
    #[must_use]
    pub fn unsealed(&self) -> Self {
        self.0
            .strip_suffix(SEALED_SUFFIX)
            .filter(|s| !s.is_empty() && !s.ends_with('/'))
            .map_or_else(|| self.clone(), |s| Self(s.to_owned()))
    }

    /// An `age` file (`.age`).
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        self.0.ends_with(SEALED_SUFFIX)
    }
}

/// Suffix of the files encrypted with `age` (SDD §16.1).
pub const SEALED_SUFFIX: &str = ".age";

impl fmt::Display for RepositoryPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_relative_paths() {
        let p = RepositoryPath::new("web-01/db-shop/2026-11-26_031500.zip").unwrap();
        assert_eq!(p.file_name(), "2026-11-26_031500.zip");
        assert!(RepositoryPath::new("/abs").is_err());
        assert!(RepositoryPath::new("a/../b").is_err());
        assert!(RepositoryPath::new("a//b").is_err());
        let sealed = p.sealed();
        assert_eq!(sealed.as_str(), "web-01/db-shop/2026-11-26_031500.zip.age");
        assert!(sealed.is_sealed() && !p.is_sealed());
        assert_eq!(sealed.sealed(), sealed);
        assert_eq!(sealed.unsealed(), p);
        assert_eq!(p.unsealed(), p);
        let subdir = RepoSubdir::parse("web-01/db-shop").unwrap();
        assert_eq!(
            RepositoryPath::in_subdir(&subdir, "x.zip")
                .unwrap()
                .as_str(),
            "web-01/db-shop/x.zip"
        );
        assert!(RepositoryPath::in_subdir(&subdir, "a/x.zip").is_err());
    }
}
