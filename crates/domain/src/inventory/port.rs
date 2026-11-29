//! TCP port.

use std::fmt;

use crate::shared::DomainError;

/// A TCP port in `1..=65535`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Port(u16);

impl Port {
    pub const SSH: Self = Self(22);
    pub const FTP: Self = Self(21);
    pub const MYSQL: Self = Self(3306);
    pub const POSTGRES: Self = Self(5432);
    pub const MONGO: Self = Self(27017);
    pub const REDIS: Self = Self(6379);

    pub fn new(port: u16) -> Result<Self, DomainError> {
        if port == 0 {
            return Err(DomainError::invalid("port", "must be between 1 and 65535"));
        }
        Ok(Self(port))
    }

    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for Port {
    type Error = DomainError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl fmt::Display for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_rejected() {
        assert!(Port::new(0).is_err());
        assert_eq!(Port::new(3306).unwrap(), Port::MYSQL);
    }
}
