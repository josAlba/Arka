//! The small JSON files of a repository (format §2, §3 and §9) and the names of its objects
//! (format §1), relative to the root of the destination.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::chunker::{AVG, MAX, MIN};
use crate::keys::{DedupKey, KeyId, PackId};
use crate::{DedupError, FORMAT_VERSION, Result, hex, pack};

/// Folder of the repository inside the root of a destination.
pub const DEDUP_DIR: &str = ".arka/dedup";
/// `repo.json`.
pub const REPO_FILE: &str = ".arka/dedup/repo.json";
/// `key.age` (only in destinations that encrypt).
pub const KEY_FILE: &str = ".arka/dedup/key.age";
/// Its MAC (format §3.1, [`crate::meta_mac`]): only in destinations that encrypt.
pub const KEY_MAC_FILE: &str = ".arka/dedup/key.age.mac";
/// The name `key.age` is authenticated under (its path inside `.arka/`).
pub const KEY_MAC_NAME: &str = "dedup/key.age";
/// `RECOVERY.md`.
pub const RECOVERY_FILE: &str = ".arka/dedup/RECOVERY.md";
/// Folder of the packs.
pub const PACKS_DIR: &str = ".arka/dedup/packs";
/// Folder of the index segments.
pub const INDEX_DIR: &str = ".arka/dedup/index";
/// Folder of the lock files.
pub const LOCKS_DIR: &str = ".arka/dedup/locks";

/// Suffix of an encrypted object.
pub const AGE_SUFFIX: &str = ".age";

/// `packs/<aa>/<pack-id>.pack[.age]`.
pub fn pack_path(id: &PackId, encrypted: bool) -> String {
    let h = id.to_hex();
    format!(
        "{PACKS_DIR}/{}/{h}.pack{}",
        &h[..2],
        if encrypted { AGE_SUFFIX } else { "" }
    )
}

/// The pack id of a pack path or file name (`None` if it is not one).
pub fn pack_id_from_name(name: &str) -> Option<PackId> {
    let file = name.rsplit('/').next()?;
    let stem = file
        .strip_suffix(".pack.age")
        .or_else(|| file.strip_suffix(".pack"))?;
    PackId::from_hex(stem).filter(|id| id.to_hex() == stem)
}

/// `index/<segment name>`.
pub fn segment_path(name: &str) -> String {
    format!("{INDEX_DIR}/{name}")
}

/// `locks/<install-id>.json`.
pub fn lock_path(install_id: &str) -> String {
    format!("{LOCKS_DIR}/{install_id}.json")
}

/// The tree of a version: `<version>.tree.zst[.age]` (in `<server>/<task>/`).
pub fn tree_file_name(version: &str, encrypted: bool) -> String {
    format!(
        "{version}.tree.zst{}",
        if encrypted { AGE_SUFFIX } else { "" }
    )
}

/// The version name of a tree file name (`None` if it is not one).
pub fn version_of_tree(file: &str) -> Option<&str> {
    file.strip_suffix(".tree.zst.age")
        .or_else(|| file.strip_suffix(".tree.zst"))
        .filter(|v| !v.is_empty())
}

/// Parameters of the chunker in `repo.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkerParams {
    /// `fastcdc2020-keyed`.
    pub algorithm: String,
    /// [`MIN`].
    pub min: u64,
    /// [`AVG`].
    pub avg: u64,
    /// [`MAX`].
    pub max: u64,
}

/// `repo.json` (format §2): written once, in plaintext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfig {
    /// `arka-dedup`.
    pub format: String,
    /// [`FORMAT_VERSION`].
    pub format_version: u32,
    /// UUID v7 of the repository (not the destination's id).
    pub repo_id: String,
    /// RFC 3339.
    pub created_at: String,
    /// Whether the destination encrypts.
    pub encrypted: bool,
    /// The chunker.
    pub chunker: ChunkerParams,
    /// `hmac-sha256`.
    pub chunk_id: String,
    /// `sha256`.
    pub pack_id: String,
    /// `zstd`.
    pub compression: String,
    /// [`pack::TARGET_SIZE`].
    pub pack_target: u64,
    /// [`pack::MAX_SIZE`].
    pub pack_max: u64,
}

/// Algorithm name of the chunker of format 1.
pub const CHUNKER_ALGORITHM: &str = "fastcdc2020-keyed";

impl RepoConfig {
    /// The `repo.json` of a new repository.
    pub fn new(repo_id: [u8; 16], created_at: DateTime<Utc>, encrypted: bool) -> Self {
        Self {
            format: "arka-dedup".into(),
            format_version: FORMAT_VERSION,
            repo_id: uuid_text(&repo_id),
            created_at: created_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            encrypted,
            chunker: ChunkerParams {
                algorithm: CHUNKER_ALGORITHM.into(),
                min: MIN as u64,
                avg: AVG as u64,
                max: MAX as u64,
            },
            chunk_id: "hmac-sha256".into(),
            pack_id: "sha256".into(),
            compression: "zstd".into(),
            pack_target: pack::TARGET_SIZE,
            pack_max: pack::MAX_SIZE,
        }
    }

    /// The 16 bytes of `repo_id`.
    pub fn repo_id_bytes(&self) -> Result<[u8; 16]> {
        parse_uuid(&self.repo_id).ok_or_else(|| DedupError::corrupt("repo.json", "bad repo_id"))
    }

    /// Pretty JSON.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(self).map_err(|e| DedupError::Invalid(e.to_string()))
    }

    /// Parses and checks `repo.json`: rejects newer versions and unknown algorithms.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        const WHAT: &str = "repo.json";
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| DedupError::corrupt(WHAT, e.to_string()))?;
        if value.get("format").and_then(|v| v.as_str()) != Some("arka-dedup") {
            return Err(DedupError::corrupt(
                WHAT,
                "not an Arka deduplicated repository",
            ));
        }
        match value.get("format_version").and_then(|v| v.as_u64()) {
            Some(1) => {}
            Some(v) => return Err(DedupError::unsupported(WHAT, format!("format_version {v}"))),
            None => return Err(DedupError::corrupt(WHAT, "no format_version")),
        }
        let config: Self =
            serde_json::from_value(value).map_err(|e| DedupError::corrupt(WHAT, e.to_string()))?;
        let expected = Self::new([0; 16], DateTime::UNIX_EPOCH, config.encrypted);
        let unsupported = |field: &str, value: &dyn std::fmt::Debug| {
            Err(DedupError::unsupported(WHAT, format!("{field} {value:?}")))
        };
        if config.chunker != expected.chunker {
            return unsupported("chunker", &config.chunker);
        }
        if config.chunk_id != expected.chunk_id {
            return unsupported("chunk_id", &config.chunk_id);
        }
        if config.pack_id != expected.pack_id {
            return unsupported("pack_id", &config.pack_id);
        }
        if config.compression != expected.compression {
            return unsupported("compression", &config.compression);
        }
        if config.pack_max > pack::MAX_SIZE || config.pack_target > config.pack_max {
            return unsupported("pack size", &config.pack_max);
        }
        config.repo_id_bytes()?;
        Ok(config)
    }
}

/// Hyphenated lowercase text of a UUID.
pub fn uuid_text(bytes: &[u8; 16]) -> String {
    let h = hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// The 16 bytes of a hyphenated UUID.
pub fn parse_uuid(text: &str) -> Option<[u8; 16]> {
    let b = text.as_bytes();
    if b.len() != 36 || [8, 13, 18, 23].iter().any(|&i| b[i] != b'-') {
        return None;
    }
    let compact: String = text.chars().filter(|c| *c != '-').collect();
    hex::decode_array::<16>(&compact)
}

/// One epoch inside `key.age`.
#[derive(Clone, Serialize, Deserialize)]
pub struct KeyRecord {
    /// [`KeyId`] as hex.
    pub key_id: String,
    /// `K` in base64.
    pub key: String,
    /// RFC 3339.
    pub created_at: String,
}

/// The plaintext of `key.age` (format §3): every epoch the repository used, newest first.
/// It holds secrets: never log it.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct KeyFile {
    /// The epochs.
    pub keys: Vec<KeyRecord>,
}

impl std::fmt::Debug for KeyFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ids: Vec<&str> = self.keys.iter().map(|k| k.key_id.as_str()).collect();
        write!(f, "KeyFile({ids:?}, <redacted>)")
    }
}

impl KeyFile {
    /// Adds `key` as the newest epoch (no-op if it is already there).
    pub fn push(&mut self, key: &DedupKey, created_at: DateTime<Utc>) {
        let id = key.key_id().to_hex();
        if self.keys.iter().any(|k| k.key_id == id) {
            return;
        }
        self.keys.insert(
            0,
            KeyRecord {
                key_id: id,
                key: STANDARD.encode(key.as_bytes()),
                created_at: created_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            },
        );
    }

    /// JSON (to encrypt with `age`).
    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(|e| DedupError::Invalid(e.to_string()))
    }

    /// Parses the decrypted `key.age` and checks that every key matches its id.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let file: Self = serde_json::from_slice(bytes)
            .map_err(|e| DedupError::corrupt("key.age", e.to_string()))?;
        file.keys()?;
        Ok(file)
    }

    /// The keys, newest first.
    pub fn keys(&self) -> Result<Vec<DedupKey>> {
        self.keys
            .iter()
            .map(|r| {
                let raw = STANDARD
                    .decode(&r.key)
                    .map_err(|_| DedupError::corrupt("key.age", "bad base64"))?;
                let bytes: [u8; 32] = raw
                    .try_into()
                    .map_err(|_| DedupError::corrupt("key.age", "a key is not 32 bytes"))?;
                let key = DedupKey::from_bytes(bytes);
                if Some(key.key_id()) != KeyId::from_hex(&r.key_id) {
                    return Err(DedupError::corrupt(
                        "key.age",
                        "a key does not match its id",
                    ));
                }
                Ok(key)
            })
            .collect()
    }
}

/// What a lock is held for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LockKind {
    /// Writing versions.
    Write,
    /// Compacting.
    Prune,
}

/// `locks/<install-id>.json` (format §9), in plaintext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockFile {
    /// Installation that holds it.
    pub install_id: String,
    /// Name of its computer.
    pub host: String,
    /// What for.
    pub kind: LockKind,
    /// RFC 3339.
    pub acquired_at: String,
    /// RFC 3339; renewed every [`LockFile::REFRESH_SECS`].
    pub refreshed_at: String,
}

impl LockFile {
    /// The holder renews its lock this often.
    pub const REFRESH_SECS: i64 = 5 * 60;
    /// A lock not renewed for this long is stale.
    pub const TTL_SECS: i64 = 30 * 60;

    /// A lock taken now.
    pub fn new(install_id: &str, host: &str, kind: LockKind, now: DateTime<Utc>) -> Self {
        let at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        Self {
            install_id: install_id.into(),
            host: host.into(),
            kind,
            acquired_at: at.clone(),
            refreshed_at: at,
        }
    }

    /// Renews it.
    pub fn refresh(&mut self, now: DateTime<Utc>) {
        self.refreshed_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    }

    /// Whether it still holds at `now` (an unreadable date counts as stale).
    pub fn is_live(&self, now: DateTime<Utc>) -> bool {
        DateTime::parse_from_rfc3339(&self.refreshed_at)
            .map(|t| (now - t.with_timezone(&Utc)).num_seconds() < Self::TTL_SECS)
            .unwrap_or(false)
    }

    /// JSON.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(self).map_err(|e| DedupError::Invalid(e.to_string()))
    }

    /// Parses a lock file.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        serde_json::from_slice(bytes).map_err(|e| DedupError::corrupt("lock file", e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn repo_json_round_trips_and_rejects_the_unknown() {
        let id = parse_uuid("01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11").unwrap();
        let config = RepoConfig::new(id, at("2026-12-01T03:15:00Z"), true);
        let json = config.to_json().unwrap();
        let back = RepoConfig::from_json(&json).unwrap();
        assert_eq!(back, config);
        assert_eq!(back.repo_id_bytes().unwrap(), id);
        assert_eq!(back.created_at, "2026-12-01T03:15:00Z");

        let mut v: serde_json::Value = serde_json::from_slice(&json).unwrap();
        v["format_version"] = 2.into();
        assert!(matches!(
            RepoConfig::from_json(&serde_json::to_vec(&v).unwrap()),
            Err(DedupError::Unsupported { .. })
        ));
        let mut v: serde_json::Value = serde_json::from_slice(&json).unwrap();
        v["compression"] = "lz4".into();
        assert!(matches!(
            RepoConfig::from_json(&serde_json::to_vec(&v).unwrap()),
            Err(DedupError::Unsupported { .. })
        ));
        let mut v: serde_json::Value = serde_json::from_slice(&json).unwrap();
        v["chunker"]["avg"] = 4096.into();
        assert!(RepoConfig::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
        assert!(RepoConfig::from_json(b"{}").is_err());
    }

    #[test]
    fn key_file_round_trips_and_checks_ids() {
        let a = DedupKey::from_bytes([1; 32]);
        let b = DedupKey::from_bytes([2; 32]);
        let mut file = KeyFile::default();
        file.push(&a, at("2026-01-01T00:00:00Z"));
        file.push(&b, at("2026-02-01T00:00:00Z"));
        file.push(&a, at("2026-03-01T00:00:00Z"));
        let back = KeyFile::from_json(&file.to_json().unwrap()).unwrap();
        let keys = back.keys().unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].as_bytes(), b.as_bytes(), "newest first");
        assert!(!format!("{back:?}").contains(&back.keys[0].key));

        let mut bad = back.clone();
        bad.keys[0].key_id = a.key_id().to_hex();
        assert!(KeyFile::from_json(&bad.to_json().unwrap()).is_err());
    }

    #[test]
    fn locks_expire() {
        let lock = LockFile::new(
            "i1",
            "mac-mini",
            LockKind::Write,
            at("2026-01-01T10:00:00Z"),
        );
        let back = LockFile::from_json(&lock.to_json().unwrap()).unwrap();
        assert_eq!(back, lock);
        assert!(lock.is_live(at("2026-01-01T10:29:59Z")));
        assert!(!lock.is_live(at("2026-01-01T10:30:00Z")));
        assert!(
            String::from_utf8(lock.to_json().unwrap())
                .unwrap()
                .contains("\"write\"")
        );
    }

    #[test]
    fn object_names() {
        let id = PackId([0xab; 32]);
        let p = pack_path(&id, true);
        assert!(p.starts_with(".arka/dedup/packs/ab/abab"), "{p}");
        assert!(p.ends_with(".pack.age"));
        assert_eq!(pack_id_from_name(&p), Some(id));
        assert_eq!(pack_id_from_name(&pack_path(&id, false)), Some(id));
        assert_eq!(pack_id_from_name("x.pack.partial"), None);
        assert_eq!(
            tree_file_name("2026-11-26_031500", false),
            "2026-11-26_031500.tree.zst"
        );
        assert_eq!(
            version_of_tree("2026-11-26_031500.tree.zst.age"),
            Some("2026-11-26_031500")
        );
        assert_eq!(version_of_tree("x.zip"), None);
    }
}
