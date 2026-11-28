//! A SHA-256 digest in hexadecimal.

use std::fmt;
use std::str::FromStr;

use super::DomainError;

/// A SHA-256 digest: exactly 64 hexadecimal characters, normalised to lowercase.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Sha256(String);

impl Sha256 {
    pub fn new(hex: impl AsRef<str>) -> Result<Self, DomainError> {
        let hex = hex.as_ref().trim();
        if hex.len() != 64 {
            return Err(DomainError::invalid(
                "sha256",
                format!("expected 64 hex characters, got {}", hex.len()),
            ));
        }
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DomainError::invalid(
                "sha256",
                "only hexadecimal characters are allowed",
            ));
        }
        Ok(Self(hex.to_ascii_lowercase()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Short form for display: `9f2c…e41a`.
    #[must_use]
    pub fn short(&self) -> String {
        let (head, tail) = (&self.0[..4], &self.0[60..]);
        format!("{head}…{tail}")
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Sha256 {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<&str> for Sha256 {
    type Error = DomainError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "9F2C000000000000000000000000000000000000000000000000000000AAe41a";

    #[test]
    fn valid_digest_is_lowercased() {
        let sha = Sha256::new(HEX).unwrap();
        assert_eq!(sha.as_str(), HEX.to_ascii_lowercase());
        assert_eq!(sha.short(), "9f2c…e41a");
    }

    #[test]
    fn invalid_digests_are_rejected() {
        assert!(Sha256::new("abc").is_err());
        assert!(Sha256::new("z".repeat(64)).is_err());
        assert!(Sha256::new("a".repeat(65)).is_err());
    }
}
