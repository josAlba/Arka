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
}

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
