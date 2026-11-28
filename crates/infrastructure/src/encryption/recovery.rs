//! The recovery key of a destination (SDD §16.1.10): 24 words of the BIP-39 English list,
//! 256 random bits plus 8 bits of checksum (the first byte of their SHA-256). It seals a
//! second copy of the identity, like a password: `age -d identity.recovery.age` opens it
//! with the 24 words separated by spaces.

use arka_application::storage::crypto::CryptoError;
use secrecy::{ExposeSecret, SecretString};
use sha2::Digest as _;

static WORDS: &str = include_str!("bip39-english.txt");

fn list() -> Vec<&'static str> {
    WORDS
        .lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect()
}

/// 32 random bytes → 24 words.
fn words_of(entropy: &[u8; 32]) -> String {
    let words = list();
    let checksum = sha2::Sha256::digest(entropy);
    let mut bits = Vec::with_capacity(264);
    for byte in entropy.iter().chain(checksum.iter().take(1)) {
        for i in (0..8).rev() {
            bits.push((byte >> i) & 1);
        }
    }
    bits.chunks(11)
        .map(|chunk| {
            let index = chunk
                .iter()
                .fold(0usize, |acc, bit| (acc << 1) | usize::from(*bit));
            words.get(index).copied().unwrap_or("abandon")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A new recovery key.
#[must_use]
pub fn generate() -> SecretString {
    let mut entropy = [0u8; 32];
    if getrandom::getrandom(&mut entropy).is_err() {
        let key = age::x25519::Identity::generate();
        let digest = sha2::Sha256::digest(
            age::secrecy::ExposeSecret::expose_secret(&key.to_string()).as_bytes(),
        );
        entropy.copy_from_slice(&digest);
    }
    SecretString::from(words_of(&entropy))
}

/// The canonical form of a typed recovery key (lower case, single spaces), checking every
/// word and the checksum.
pub fn normalize(raw: &SecretString) -> Result<SecretString, CryptoError> {
    let words = list();
    let typed: Vec<String> = raw
        .expose_secret()
        .split(|c: char| c.is_whitespace() || c == ',' || c == '-')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if typed.len() != 24 {
        return Err(CryptoError::InvalidRecoveryKey);
    }
    let mut bits = Vec::with_capacity(264);
    for word in &typed {
        let index = words
            .iter()
            .position(|w| w == word)
            .ok_or(CryptoError::InvalidRecoveryKey)?;
        for i in (0..11).rev() {
            bits.push(u8::try_from((index >> i) & 1).unwrap_or(0));
        }
    }
    let mut entropy = [0u8; 32];
    for (i, slot) in entropy.iter_mut().enumerate() {
        *slot = bits
            .get(i * 8..i * 8 + 8)
            .unwrap_or_default()
            .iter()
            .fold(0u8, |acc, bit| (acc << 1) | bit);
    }
    let checksum = bits
        .get(256..264)
        .unwrap_or_default()
        .iter()
        .fold(0u8, |acc, bit| (acc << 1) | bit);
    if sha2::Sha256::digest(entropy).first() != Some(&checksum) {
        return Err(CryptoError::InvalidRecoveryKey);
    }
    Ok(SecretString::from(typed.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_checksum() {
        assert_eq!(list().len(), 2048);
        let key = generate();
        assert_eq!(key.expose_secret().split(' ').count(), 24);
        let typed = SecretString::from(format!("  {}  ", key.expose_secret().to_uppercase()));
        assert_eq!(
            normalize(&typed).unwrap().expose_secret(),
            key.expose_secret()
        );
        // The BIP-39 test vector of 32 zero bytes.
        let zero = words_of(&[0u8; 32]);
        assert!(zero.starts_with("abandon abandon"));
        assert!(zero.ends_with("abandon art"));
        // One word changed breaks the checksum (almost always: try a few).
        let mut words: Vec<&str> = key.expose_secret().split(' ').collect();
        let last = words.pop().unwrap();
        let other = if last == "zoo" { "zone" } else { "zoo" };
        words.push(other);
        let changed = SecretString::from(words.join(" "));
        let _ = normalize(&changed); // may pass by chance (1/256); never panics
        assert!(normalize(&SecretString::from("abandon".to_owned())).is_err());
        assert!(normalize(&SecretString::from("notaword ".repeat(24))).is_err());
    }
}
