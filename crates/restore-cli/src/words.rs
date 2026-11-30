//! The recovery key of a destination (SDD §16.1.10): 24 words of the BIP-39 English list
//! (256 random bits and 8 of checksum). It opens `.arka/keys/identity.recovery.age` like a
//! password, written in lower case with single spaces.

use sha2::Digest as _;

/// The same list as the app (one word per line).
static WORDS: &str = include_str!("../../infrastructure/src/encryption/bip39-english.txt");

fn list() -> Vec<&'static str> {
    WORDS
        .lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect()
}

/// Whether what the user typed looks like a recovery key rather than a password (many
/// words).
#[must_use]
pub fn looks_like_recovery_key(typed: &str) -> bool {
    split(typed).count() >= 12
}

fn split(typed: &str) -> impl Iterator<Item = &str> {
    typed
        .split(|c: char| c.is_whitespace() || c == ',' || c == '-')
        .filter(|w| !w.is_empty())
}

/// The canonical form of a typed recovery key, checking every word and the checksum.
/// `None`: not a valid recovery key.
#[must_use]
pub fn normalize(typed: &str) -> Option<String> {
    let words = list();
    let typed: Vec<String> = split(typed).map(str::to_lowercase).collect();
    if typed.len() != 24 {
        return None;
    }
    let mut bits = Vec::with_capacity(264);
    for word in &typed {
        let index = words.iter().position(|w| w == word)?;
        for i in (0..11).rev() {
            bits.push(u8::from((index >> i) & 1 == 1));
        }
    }
    let byte = |range: std::ops::Range<usize>| {
        bits.get(range)
            .unwrap_or_default()
            .iter()
            .fold(0u8, |acc, bit| (acc << 1) | bit)
    };
    let mut entropy = [0u8; 32];
    for (i, slot) in entropy.iter_mut().enumerate() {
        *slot = byte(i * 8..i * 8 + 8);
    }
    if sha2::Sha256::digest(entropy).first() != Some(&byte(256..264)) {
        return None;
    }
    Some(typed.join(" "))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_bip39_vector_of_zero_bytes() {
        assert_eq!(list().len(), 2048);
        // 32 zero bytes: 23 × "abandon" and "art".
        let mut key = "abandon ".repeat(23);
        key.push_str("art");
        assert_eq!(normalize(&key.to_uppercase()).unwrap(), key);
        assert!(looks_like_recovery_key(&key));
        assert!(!looks_like_recovery_key("una contraseña larga"));
        // Wrong checksum, wrong word, wrong count.
        let mut bad = "abandon ".repeat(23);
        bad.push_str("zoo");
        assert!(normalize(&bad).is_none());
        assert!(normalize(&"notaword ".repeat(24)).is_none());
        assert!(normalize("abandon art").is_none());
    }
}
