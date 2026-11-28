//! SSH host key fingerprint.

use std::fmt;

use crate::shared::DomainError;

/// OpenSSH style fingerprint: `SHA256:<base64>` (padding optional).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostKeyFingerprint(String);

impl HostKeyFingerprint {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        let Some(body) = raw.strip_prefix("SHA256:") else {
            return Err(DomainError::invalid(
                "host_key",
                "expected an OpenSSH 'SHA256:…' fingerprint",
            ));
        };
        let body = body.trim_end_matches('=');
        let valid = (40..=44).contains(&body.len())
            && body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
        if !valid {
            return Err(DomainError::invalid(
                "host_key",
                "the SHA-256 fingerprint must be base64",
            ));
        }
        Ok(Self(format!("SHA256:{body}")))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HostKeyFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_fingerprint() {
        let fp =
            HostKeyFingerprint::new("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s=").unwrap();
        assert_eq!(
            fp.as_str(),
            "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s"
        );
        assert!(HostKeyFingerprint::new("MD5:aa:bb").is_err());
        assert!(HostKeyFingerprint::new("SHA256:short").is_err());
    }
}
