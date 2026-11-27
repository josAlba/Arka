//! URL/path friendly identifiers derived from names.

use std::fmt;

use super::DomainError;

/// Lowercase ASCII `[a-z0-9-]`, no leading, trailing or repeated dashes, at most 64 chars.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slug(String);

impl Slug {
    pub const MAX_LEN: usize = 64;

    /// Derives a slug from arbitrary text: `"Web 01 (Producción)"` → `"web-01-produccion"`,
    /// `"/var/www"` → `"var-www"`.
    pub fn from_text(text: &str) -> Result<Self, DomainError> {
        let mut out = String::with_capacity(text.len());
        let mut pending_dash = false;
        for c in text.chars().flat_map(fold_char) {
            if c.is_ascii_alphanumeric() {
                if pending_dash && !out.is_empty() {
                    out.push('-');
                }
                pending_dash = false;
                out.push(c.to_ascii_lowercase());
            } else {
                pending_dash = true;
            }
        }
        if out.len() > Self::MAX_LEN {
            out.truncate(Self::MAX_LEN);
            while out.ends_with('-') {
                out.pop();
            }
        }
        if out.is_empty() {
            return Err(DomainError::invalid(
                "slug",
                format!("'{text}' has no letters or digits"),
            ));
        }
        Ok(Self(out))
    }

    /// Validates a string that must already be a slug (e.g. read from storage).
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let valid = !raw.is_empty()
            && raw.len() <= Self::MAX_LEN
            && raw
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !raw.starts_with('-')
            && !raw.ends_with('-')
            && !raw.contains("--");
        if valid {
            Ok(Self(raw.to_owned()))
        } else {
            Err(DomainError::invalid(
                "slug",
                format!("'{raw}' is not a slug"),
            ))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Folds common accented latin letters to ASCII; other characters pass through.
fn fold_char(c: char) -> impl Iterator<Item = char> {
    let folded: &str = match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => "a",
        'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => "e",
        'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => "i",
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' => "o",
        'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => "u",
        'ñ' | 'Ñ' => "n",
        'ç' | 'Ç' => "c",
        'ß' => "ss",
        _ => "",
    };
    let single = if folded.is_empty() { Some(c) } else { None };
    folded.chars().chain(single)
}

impl fmt::Display for Slug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugifies_names_and_paths() {
        assert_eq!(Slug::from_text("web-01").unwrap().as_str(), "web-01");
        assert_eq!(
            Slug::from_text("  Web 01 (Producción) ").unwrap().as_str(),
            "web-01-produccion"
        );
        assert_eq!(Slug::from_text("/var/www/").unwrap().as_str(), "var-www");
        assert_eq!(Slug::from_text("Straße").unwrap().as_str(), "strasse");
    }

    #[test]
    fn empty_slug_is_rejected() {
        assert!(Slug::from_text("///").is_err());
        assert!(Slug::from_text("").is_err());
    }

    #[test]
    fn long_text_is_truncated() {
        let slug = Slug::from_text(&"a".repeat(100)).unwrap();
        assert_eq!(slug.as_str().len(), Slug::MAX_LEN);
    }

    #[test]
    fn parse_checks_format() {
        assert!(Slug::parse("db-shop").is_ok());
        assert!(Slug::parse("Db").is_err());
        assert!(Slug::parse("-a").is_err());
        assert!(Slug::parse("a--b").is_err());
    }
}
