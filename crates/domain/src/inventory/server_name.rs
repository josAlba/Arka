//! Server name and tags.

use crate::shared::text::text_newtype;

text_newtype!(
    /// Display name of a server (`web-01`). Unique across the inventory.
    ServerName,
    "server_name",
    64
);

text_newtype!(
    /// Free label to group servers (`production`).
    Tag,
    "tag",
    32
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(ServerName::new("  web-01 ").unwrap().as_str(), "web-01");
        assert!(ServerName::new("   ").is_err());
        assert!(ServerName::new("a".repeat(65)).is_err());
        assert!(ServerName::new("a\nb").is_err());
        assert!(Tag::new("prod").is_ok());
    }
}
