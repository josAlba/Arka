//! Database and table identifiers.

use std::fmt;

use crate::shared::DomainError;

fn identifier(field: &'static str, raw: &str) -> Result<String, DomainError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().count() > 64 {
        return Err(DomainError::invalid(field, "must be 1..=64 characters"));
    }
    if raw
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | '`'))
    {
        return Err(DomainError::invalid(
            field,
            "must not contain control characters, '/', '\\' or '`'",
        ));
    }
    Ok(raw.to_owned())
}

macro_rules! identifier_newtype {
    ($(#[$meta:meta])* $name:ident, $field:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
                identifier($field, raw.as_ref()).map(Self)
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = DomainError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }
    };
}

identifier_newtype!(
    /// Name of a database (`shop`).
    DbName,
    "database"
);
identifier_newtype!(
    /// Name of a table (`orders`).
    TableName,
    "table"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_identifiers() {
        assert!(DbName::new("shop").is_ok());
        assert!(DbName::new("").is_err());
        assert!(DbName::new("a/b").is_err());
        assert!(TableName::new("x".repeat(65)).is_err());
    }
}
