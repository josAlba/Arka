//! Opaque reference to a secret stored in the keychain.

use std::fmt;

use crate::shared::DomainError;

/// A reference (key) to a secret in the system keychain. It never holds the secret itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SecretRef(String);

impl SecretRef {
    pub const MAX_LEN: usize = 256;

    pub fn new(reference: impl AsRef<str>) -> Result<Self, DomainError> {
        let reference = reference.as_ref();
        if reference.is_empty() || reference.len() > Self::MAX_LEN {
            return Err(DomainError::invalid(
                "secret_ref",
                format!("must be 1..={} bytes", Self::MAX_LEN),
            ));
        }
        if reference
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(DomainError::invalid(
                "secret_ref",
                "must not contain whitespace or control characters",
            ));
        }
        Ok(Self(reference.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_reference() {
        assert!(SecretRef::new("arka/server/1/mysql").is_ok());
        assert!(SecretRef::new("").is_err());
        assert!(SecretRef::new("has space").is_err());
    }
}
