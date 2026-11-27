//! SSH authentication methods.

use std::fmt;

use super::SecretRef;
use crate::shared::DomainError;

/// How to authenticate against an SSH server.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SshAuth {
    Password(SecretRef),
    PrivateKey {
        path: KeyFilePath,
        passphrase: Option<SecretRef>,
    },
}

/// Path of a private key file on this computer: absolute (`/…`, or `C:\…` on Windows) or
/// starting with `~/`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyFilePath(String);

impl KeyFilePath {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        let windows_absolute = matches!(
            raw.as_bytes(),
            [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic()
        );
        if !(raw.starts_with('/') || raw.starts_with("~/") || windows_absolute) {
            return Err(DomainError::invalid(
                "key_path",
                "must be absolute or start with '~/'",
            ));
        }
        if raw.chars().any(char::is_control) || raw.len() > 1024 {
            return Err(DomainError::invalid("key_path", "invalid path"));
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for KeyFilePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_path_must_be_absolute() {
        assert!(KeyFilePath::new("~/.ssh/id_ed25519").is_ok());
        assert!(KeyFilePath::new("/Users/me/.ssh/id_rsa").is_ok());
        assert!(KeyFilePath::new("id_rsa").is_err());
        assert!(KeyFilePath::new(r"C:\Users\ana\.ssh\id_ed25519").is_ok());
        assert!(KeyFilePath::new("C:id_rsa").is_err());
    }
}
