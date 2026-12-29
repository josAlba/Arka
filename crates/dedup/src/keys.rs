//! The deduplication key and what derives from it (format §3).
//!
//! ```text
//! salt   = "arka-dedup/1"
//! id_key = HKDF-Expand(HKDF-Extract(salt, K), "chunk-id",     32)
//! gear   = HKDF-Expand(HKDF-Extract(salt, K), "fastcdc-gear", 2048) → 256 u64 LE
//! key_id = SHA-256("arka-dedup/1 key-id" ‖ K)[0..8]
//! ```

use std::fmt;

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

use crate::chunker::Gear;
use crate::{DedupError, Result, hex};

/// HKDF salt of format 1.
pub const HKDF_SALT: &[u8] = b"arka-dedup/1";
/// HKDF info of the chunk-id key.
pub const INFO_CHUNK_ID: &[u8] = b"chunk-id";
/// HKDF info of the gear table.
pub const INFO_GEAR: &[u8] = b"fastcdc-gear";
/// Prefix hashed with `K` to get its key id.
pub const KEY_ID_PREFIX: &[u8] = b"arka-dedup/1 key-id";

macro_rules! byte_id {
    ($(#[$doc:meta])* $name:ident, $len:expr) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub [u8; $len]);

        impl $name {
            /// Byte length of the id.
            pub const LEN: usize = $len;

            /// From lowercase (or uppercase) hexadecimal.
            pub fn from_hex(text: &str) -> Option<Self> {
                hex::decode_array::<$len>(text).map(Self)
            }

            /// Lowercase hexadecimal.
            pub fn to_hex(&self) -> String {
                hex::encode(&self.0)
            }

            /// From a slice of exactly the right length.
            pub fn from_slice(bytes: &[u8]) -> Option<Self> {
                <[u8; $len]>::try_from(bytes).ok().map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.to_hex())
            }
        }
    };
}

byte_id!(
    /// Id of a chunk: `HMAC-SHA256(id_key, chunk)`.
    ChunkId,
    32
);
byte_id!(
    /// Id of a pack: SHA-256 of the pack file as stored (after encryption, if any).
    PackId,
    32
);
byte_id!(
    /// Id of a deduplication key (its epoch): the first 8 bytes of
    /// `SHA-256("arka-dedup/1 key-id" ‖ K)`.
    KeyId,
    8
);

/// The deduplication key `K` (32 random bytes, one per installation). It never appears in
/// `Debug` output.
#[derive(Clone)]
pub struct DedupKey([u8; 32]);

impl DedupKey {
    /// Byte length of `K`.
    pub const LEN: usize = 32;

    /// A key from its bytes (from the keychain or `key.age`).
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// A fresh random key (a new epoch).
    pub fn generate() -> Result<Self> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|e| DedupError::Io(std::io::Error::other(e.to_string())))?;
        Ok(Self(bytes))
    }

    /// The raw bytes, to store them in the keychain or in `key.age`.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Its key id.
    pub fn key_id(&self) -> KeyId {
        let mut hasher = Sha256::new();
        hasher.update(KEY_ID_PREFIX);
        hasher.update(self.0);
        let digest = hasher.finalize();
        let mut id = [0u8; 8];
        id.copy_from_slice(&digest[..8]);
        KeyId(id)
    }

    /// An HMAC of `data` with this key: a marker stored in clear in the destination that
    /// this installation can check without the identity of the destination (the key itself
    /// never leaves the keychain).
    pub fn sign(&self, data: &[u8]) -> [u8; 32] {
        use hmac::Mac;
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.0)
            .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
        mac.update(b"arka-key-age-marker\0");
        mac.update(data);
        let out = mac.finalize().into_bytes();
        let mut mac = [0u8; 32];
        mac.copy_from_slice(&out);
        mac
    }

    /// Derives the chunk-id key and the gear table.
    pub fn derive(&self) -> Keys {
        let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), &self.0);
        let mut id_key = [0u8; 32];
        let mut gear = [0u8; 2048];
        // Both lengths are far below HKDF's limit (255 × 32 bytes): `expand` cannot fail.
        let ok = hk.expand(INFO_CHUNK_ID, &mut id_key).is_ok()
            && hk.expand(INFO_GEAR, &mut gear).is_ok();
        debug_assert!(ok, "HKDF output lengths are constant and valid");
        Keys::from_parts(self.key_id(), id_key, Gear::from_bytes(&gear))
    }
}

impl fmt::Debug for DedupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DedupKey({}, <redacted>)", self.key_id())
    }
}

/// What a writer needs from `K`: its id, the keyed HMAC for chunk ids and the gear table.
#[derive(Clone)]
pub struct Keys {
    key_id: KeyId,
    id_key: [u8; 32],
    mac: Hmac<Sha256>,
    gear: Gear,
}

impl Keys {
    fn from_parts(key_id: KeyId, id_key: [u8; 32], gear: Gear) -> Self {
        // HMAC accepts keys of any length: this cannot fail.
        let mac = match <Hmac<Sha256> as KeyInit>::new_from_slice(&id_key) {
            Ok(mac) => mac,
            Err(_) => unreachable_hmac(),
        };
        Self {
            key_id,
            id_key,
            mac,
            gear,
        }
    }

    /// The epoch of these keys.
    pub fn key_id(&self) -> KeyId {
        self.key_id
    }

    /// The derived chunk-id key (test vectors only; it is as secret as `K`).
    pub fn id_key(&self) -> &[u8; 32] {
        &self.id_key
    }

    /// The gear table of the chunker.
    pub fn gear(&self) -> &Gear {
        &self.gear
    }

    /// `HMAC-SHA256(id_key, data)`.
    pub fn chunk_id(&self, data: &[u8]) -> ChunkId {
        let mut mac = self.mac.clone();
        mac.update(data);
        let out = mac.finalize().into_bytes();
        let mut id = [0u8; 32];
        id.copy_from_slice(&out);
        ChunkId(id)
    }

    /// Whether `data` is the chunk `id` (constant time).
    pub fn verify(&self, id: &ChunkId, data: &[u8]) -> bool {
        let mut mac = self.mac.clone();
        mac.update(data);
        mac.verify_slice(&id.0).is_ok()
    }
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Keys({}, <redacted>)", self.key_id)
    }
}

#[cold]
fn unreachable_hmac() -> Hmac<Sha256> {
    // `new_from_slice` only fails for fixed-size keys of another length; HMAC has none.
    // Fall back to the 32-byte constructor so this path never panics either.
    <Hmac<Sha256> as KeyInit>::new(&Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_key() {
        let key = DedupKey::from_bytes([7; 32]);
        let text = format!("{key:?} {:?}", key.derive());
        assert!(!text.contains("0707"), "{text}");
        assert!(text.contains("redacted"));
    }

    #[test]
    fn chunk_ids_depend_on_the_key() {
        let a = DedupKey::from_bytes([1; 32]).derive();
        let b = DedupKey::from_bytes([2; 32]).derive();
        assert_ne!(a.chunk_id(b"hello"), b.chunk_id(b"hello"));
        assert!(a.verify(&a.chunk_id(b"hello"), b"hello"));
        assert!(!a.verify(&a.chunk_id(b"hello"), b"hellO"));
        assert_ne!(a.key_id(), b.key_id());
    }

    #[test]
    fn generated_keys_differ() {
        let a = DedupKey::generate().unwrap();
        let b = DedupKey::generate().unwrap();
        assert_ne!(a.as_bytes(), b.as_bytes());
    }
}
