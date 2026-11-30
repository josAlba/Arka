//! The MAC of the metadata Arka keeps in a destination that encrypts (format §3.1): the
//! configuration snapshots (`.arka/config/*.age`) and `key.age`.
//!
//! Those files are encrypted with the **public** key of the destination, which sits in clear
//! next to them: anyone who can write to the destination could replace them with files of
//! their own. Each one gets a `<file>.mac` next to it, an HMAC-SHA256 with a key only the
//! **identity** of the destination gives:
//!
//! ```text
//! mac key  = HMAC-SHA256(key = "AGE-SECRET-KEY-1…" (one key of the identity), "arka meta-mac v1")
//! <file>.mac = hex(HMAC-SHA256(mac key, "arka-meta-mac-v1" 0x00 <name> 0x00 <bytes>))
//! ```
//!
//! `<name>` is the path of the file inside `.arka/` (so two files cannot be swapped) and
//! `<bytes>` what the file holds (for `key.age`, its plaintext). An identity with several
//! keys (after a rotation) checks against any of them.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::hex;

/// The suffix of the MAC of a file.
pub const MAC_SUFFIX: &str = ".mac";

const KEY_INFO: &[u8] = b"arka meta-mac v1";
const DOMAIN: &[u8] = b"arka-meta-mac-v1";

/// A MAC key (32 bytes). Never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct MetaMacKey([u8; 32]);

impl std::fmt::Debug for MetaMacKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MetaMacKey(<redacted>)")
    }
}

impl MetaMacKey {
    /// The key as hex (to keep it in the keychain).
    #[must_use]
    pub fn to_hex(&self) -> String {
        hex::encode(&self.0)
    }

    /// A key read back from [`Self::to_hex`].
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        hex::decode_array::<32>(text.trim()).map(Self)
    }
}

fn hmac(key: &[u8]) -> Hmac<Sha256> {
    // HMAC accepts keys of any length: `new_from_slice` cannot fail here.
    <Hmac<Sha256> as KeyInit>::new_from_slice(key)
        .unwrap_or_else(|_| <Hmac<Sha256> as KeyInit>::new(&Default::default()))
}

/// The MAC keys of an identity file (`AGE-SECRET-KEY-1…` lines, the newest first; comments
/// and blank lines skipped).
#[must_use]
pub fn mac_keys(identity: &str) -> Vec<MetaMacKey> {
    identity
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("AGE-SECRET-KEY-"))
        .map(|line| {
            let mut mac = hmac(line.as_bytes());
            mac.update(KEY_INFO);
            let mut key = [0u8; 32];
            key.copy_from_slice(&mac.finalize().into_bytes());
            MetaMacKey(key)
        })
        .collect()
}

fn keyed(key: &MetaMacKey, name: &str, bytes: &[u8]) -> Hmac<Sha256> {
    let mut mac = hmac(&key.0);
    mac.update(DOMAIN);
    mac.update(&[0]);
    mac.update(name.as_bytes());
    mac.update(&[0]);
    mac.update(bytes);
    mac
}

/// The text of `<name>.mac`.
#[must_use]
pub fn mac(key: &MetaMacKey, name: &str, bytes: &[u8]) -> String {
    hex::encode(&keyed(key, name, bytes).finalize().into_bytes())
}

/// Whether `text` (the content of `<name>.mac`) authenticates `bytes` with one of `keys`
/// (constant time).
#[must_use]
pub fn verify(keys: &[MetaMacKey], name: &str, bytes: &[u8], text: &[u8]) -> bool {
    let Some(tag) = std::str::from_utf8(text)
        .ok()
        .and_then(|t| hex::decode_array::<32>(t.trim()))
    else {
        return false;
    };
    keys.iter()
        .any(|key| keyed(key, name, bytes).verify_slice(&tag).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "# created\nAGE-SECRET-KEY-1NEW\n\nAGE-SECRET-KEY-1OLD\n";

    #[test]
    fn a_mac_checks_with_the_identity_only() {
        let keys = mac_keys(ID);
        assert_eq!(keys.len(), 2);
        let tag = mac(&keys[0], "config/arka-config.xml.age", b"sealed");
        assert!(verify(
            &keys,
            "config/arka-config.xml.age",
            b"sealed",
            tag.as_bytes()
        ));
        // Another content, another name or another identity: rejected.
        assert!(!verify(
            &keys,
            "config/arka-config.xml.age",
            b"Sealed",
            tag.as_bytes()
        ));
        assert!(!verify(
            &keys,
            "config/config-password.age",
            b"sealed",
            tag.as_bytes()
        ));
        let other = mac_keys("AGE-SECRET-KEY-1ATTACKER");
        assert!(!verify(
            &other,
            "config/arka-config.xml.age",
            b"sealed",
            tag.as_bytes()
        ));
        assert!(!verify(
            &keys,
            "config/arka-config.xml.age",
            b"sealed",
            b"zz"
        ));
        // An older key of the identity still checks (a file written before a rotation).
        let old = mac(&keys[1], "key.age", b"k");
        assert!(verify(
            &keys,
            "key.age",
            b"k",
            format!("{old}\n").as_bytes()
        ));
    }

    #[test]
    fn keys_round_trip_through_hex() {
        let key = mac_keys(ID).remove(0);
        assert_eq!(MetaMacKey::from_hex(&key.to_hex()), Some(key.clone()));
        assert_eq!(format!("{key:?}"), "MetaMacKey(<redacted>)");
        assert_eq!(MetaMacKey::from_hex("nothex"), None);
    }
}
