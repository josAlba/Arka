//! Absolute path on a server (or on this computer for local accesses).

use std::fmt;

use crate::shared::DomainError;

/// An absolute POSIX path: starts with `/`, no `..` segments, no trailing slash
/// (except the root `/`). Repeated slashes and `.` segments are normalised away.
///
/// A Windows drive path (`C:\Users\ana`, `C:/Users/ana`) is kept in the same POSIX form as
/// `/C:/Users/ana` (the form OpenSSH uses for Windows SFTP servers); the local connector turns
/// it back into a native path.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RemotePath(String);

impl RemotePath {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        let drive;
        let raw = if is_drive_path(raw) {
            drive = format!("/{}", raw.replace('\\', "/"));
            drive.as_str()
        } else {
            raw
        };
        if !raw.starts_with('/') {
            return Err(DomainError::invalid("remote_path", "must be absolute"));
        }
        if raw.chars().any(char::is_control) || raw.len() > 4096 {
            return Err(DomainError::invalid(
                "remote_path",
                "invalid characters or too long",
            ));
        }
        let mut segments = Vec::new();
        for segment in raw.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    return Err(DomainError::invalid(
                        "remote_path",
                        "'..' segments are not allowed",
                    ));
                }
                s => segments.push(s),
            }
        }
        Ok(Self(format!("/{}", segments.join("/"))))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_root(&self) -> bool {
        self.0 == "/"
    }
}

/// `C:\…` or `C:/…` (a drive letter, a colon and a separator).
fn is_drive_path(raw: &str) -> bool {
    matches!(
        raw.as_bytes(),
        [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic()
    )
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<&str> for RemotePath {
    type Error = DomainError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_paths() {
        assert_eq!(
            RemotePath::new("/var//www/./").unwrap().as_str(),
            "/var/www"
        );
        assert!(RemotePath::new("/").unwrap().is_root());
    }

    #[test]
    fn windows_drive_paths_use_the_posix_form() {
        assert_eq!(
            RemotePath::new(r"C:\Users\ana\Documents\")
                .unwrap()
                .as_str(),
            "/C:/Users/ana/Documents"
        );
        assert_eq!(RemotePath::new("d:/web").unwrap().as_str(), "/d:/web");
        assert_eq!(RemotePath::new("/C:/x").unwrap().as_str(), "/C:/x");
        assert!(RemotePath::new(r"C:\a\..\b").is_err());
        assert!(RemotePath::new("C:relative").is_err());
    }

    #[test]
    fn rejects_relative_and_parent_segments() {
        assert!(RemotePath::new("var/www").is_err());
        assert!(RemotePath::new("/var/../etc").is_err());
    }
}
