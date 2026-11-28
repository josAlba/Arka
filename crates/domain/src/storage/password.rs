//! Strength of the encryption password of a destination (SDD §16.1.7: "exige una fortaleza
//! mínima"). Pure and deliberately simple: length, variety and repetition. The UI shows the
//! same scale while typing; the command checks it again.

use crate::shared::DomainError;

/// Minimum length of an encryption password.
pub const MIN_PASSWORD_CHARS: usize = 12;
/// Minimum strength (`0..=4`).
pub const MIN_PASSWORD_STRENGTH: u8 = 3;

/// Strength of a password, `0` (useless) to `4` (strong).
#[must_use]
pub fn password_strength(password: &str) -> u8 {
    let chars: Vec<char> = password.chars().collect();
    let len = chars.len();
    if len < 8 {
        return 0;
    }
    let mut classes = 0u8;
    for test in [
        char::is_lowercase as fn(char) -> bool,
        char::is_uppercase,
        |c: char| c.is_ascii_digit(),
        |c: char| !c.is_alphanumeric(),
    ] {
        if chars.iter().any(|c| test(*c)) {
            classes += 1;
        }
    }
    let mut unique = chars.clone();
    unique.sort_unstable();
    unique.dedup();
    // "aaaaaaaaaaaa", "abababababab": too repetitive whatever its length.
    if unique.len() * 3 < len || unique.len() < 5 {
        return 1;
    }
    let words = password
        .split(|c: char| c.is_whitespace() || c == '-' || c == '.' || c == '_')
        .filter(|w| w.chars().count() >= 3)
        .count();
    if words >= 4 && len >= 20 {
        return 4;
    }
    let mut score = 1u8;
    if len >= MIN_PASSWORD_CHARS {
        score += 1;
    }
    if len >= 16 || classes >= 3 {
        score += 1;
    }
    if (len >= 16 && classes >= 3) || len >= 24 || (classes == 4 && len >= 14) {
        score += 1;
    }
    score.min(4)
}

/// Rejects a password that is too short or too weak ([`DomainError::WeakPassword`]).
pub fn check_password(password: &str) -> Result<(), DomainError> {
    if password.chars().count() < MIN_PASSWORD_CHARS
        || password_strength(password) < MIN_PASSWORD_STRENGTH
    {
        return Err(DomainError::WeakPassword);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale() {
        assert_eq!(password_strength(""), 0);
        assert_eq!(password_strength("abc12"), 0);
        assert_eq!(password_strength("aaaaaaaaaaaaaaaa"), 1);
        assert_eq!(password_strength("abababababababab"), 1);
        assert_eq!(password_strength("password"), 1);
        assert!(password_strength("Arka-backup-2026") >= 3);
        assert_eq!(password_strength("caballo bateria grapa correcto"), 4);
        assert!(check_password("short").is_err());
        assert!(check_password("aaaaaaaaaaaaaaaa").is_err());
        assert!(check_password("onlylowercaseletters").is_ok());
        assert!(check_password("Tr3s-Tigres-Tristes").is_ok());
        assert_eq!(check_password("abcdefghij"), Err(DomainError::WeakPassword));
    }
}
