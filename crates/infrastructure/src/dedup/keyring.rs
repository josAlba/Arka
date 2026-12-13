//! The deduplication keys of a repository whose destination encrypts (SDD §16.4, format
//! §3): `.arka/dedup/key.age` holds every epoch the repository used, encrypted for the
//! public key of the destination.
//!
//! - **Writing** needs the key of this installation (keychain) and that `key.age` holds
//!   it. Adding it to an existing `key.age` means reading it, so it needs the identity of
//!   the destination once; the local cache remembers which epochs `key.age` holds and for
//!   which key of the destination it was sealed, so the scheduled copies do not need it.
//! - **Without a key in the keychain** (another computer, a wiped keychain), the newest key
//!   of `key.age` comes back to the keychain as soon as the destination is unlocked
//!   ([`DedupService::adopt_key_impl`], or the next write while it is unlocked).
//! - After a rotation of the key of the destination, `key.age` is sealed again for the new
//!   key the next time the identity is at hand (the old key still opens it until then).

use std::collections::HashMap;

use arka_application::ports::StoreError;
use arka_application::storage::crypto::MacCheck;
use arka_application::storage::dedup::DedupOpenError;
use arka_dedup::repo::{KEY_FILE, KEY_MAC_FILE, KEY_MAC_NAME, KeyFile};
use arka_dedup::{DedupKey, KeyId, Keys};
use arka_domain::storage::Destination;

use super::repo::{Repo, blocking, dedup_error, key, lock, read_all};
use super::service::DedupService;

/// The cache's metadata: `<key of the destination>|<epoch>,<epoch>…` of `key.age`.
const SEALED_KEYS: &str = "key_age";

/// A **clear** marker in the destination with the same `<key>|<epochs>` text, signed with the
/// deduplication key. It survives a lost local cache (and is checked without the identity of
/// the destination), so a scheduled copy does not ask for the password to learn that
/// `key.age` already holds its key.
const KEY_EPOCHS_FILE: &str = ".arka/key-age.epochs";

/// What `key.age` held the last time this installation wrote or read it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Recorded {
    sealed_for: String,
    epochs: Vec<String>,
}

impl Recorded {
    fn parse(text: &str) -> Self {
        let (sealed_for, epochs) = text.split_once('|').unwrap_or((text, ""));
        Self {
            sealed_for: sealed_for.to_owned(),
            epochs: epochs
                .split(',')
                .filter(|e| !e.is_empty())
                .map(str::to_owned)
                .collect(),
        }
    }

    fn text(&self) -> String {
        format!("{}|{}", self.sealed_for, self.epochs.join(","))
    }
}

impl DedupService {
    async fn recorded(repo: &Repo) -> Result<Option<Recorded>, StoreError> {
        let cache = repo.cache.clone();
        let text = blocking(move || lock(&cache).meta(SEALED_KEYS).map_err(dedup_error)).await?;
        Ok(text.as_deref().map(Recorded::parse))
    }

    /// Reads the signed marker (if any) and checks it with `ours`.
    async fn marker(repo: &Repo, ours: &DedupKey) -> Option<Recorded> {
        let object = key(KEY_EPOCHS_FILE).ok()?;
        let bytes = read_all(&*repo.objects, &object).await.ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let (mac_hex, body) = text.split_once('\n')?;
        let claimed = arka_dedup::hex::decode_array::<32>(mac_hex.trim())?;
        if claimed != ours.sign(body.as_bytes()) {
            tracing::warn!(
                "key.age marker in the destination does not match its signature: ignored"
            );
            return None;
        }
        Some(Recorded::parse(body.trim()))
    }

    /// Writes the signed marker (best effort: it is only an optimization).
    async fn write_marker(repo: &Repo, ours: &DedupKey, recorded: &Recorded) {
        let body = recorded.text();
        let mac = arka_dedup::hex::encode(&ours.sign(body.as_bytes()));
        if let Ok(object) = key(KEY_EPOCHS_FILE) {
            let bytes = format!("{mac}\n{body}").into_bytes();
            if let Err(e) = repo.objects.put_bytes(&object, bytes).await {
                tracing::debug!(error = %e, "key.age marker not written");
            }
        }
    }

    async fn record(repo: &Repo, recorded: &Recorded) -> Result<(), StoreError> {
        let (cache, text) = (repo.cache.clone(), recorded.text());
        blocking(move || {
            lock(&cache)
                .set_meta(SEALED_KEYS, &text)
                .map_err(dedup_error)
        })
        .await
    }

    /// `key.age` decrypted: `Ok(None)` if there is none, `Locked` without the identity.
    /// Its MAC must match (format §3.1): `key.age` is sealed to the public key, which is in
    /// clear in the destination, so anyone who writes there could seal keys of their own.
    /// One without MAC (an older Arka) is accepted with a warning.
    async fn read_key_file(repo: &Repo) -> Result<Option<KeyFile>, StoreError> {
        let object = key(KEY_FILE)?;
        let bytes = match repo.read_plain(&object).await {
            Ok(bytes) => bytes,
            Err(StoreError::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mac = match read_all(&*repo.objects, &key(KEY_MAC_FILE)?).await {
            Ok(mac) => Some(mac),
            Err(StoreError::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        match repo
            .crypto
            .check_mac(KEY_MAC_NAME, &bytes, mac.as_deref())
            .await?
        {
            MacCheck::Valid => {}
            MacCheck::Missing => {
                tracing::warn!("key.age without MAC: accepted (written by an older Arka)");
            }
            MacCheck::Invalid => {
                return Err(StoreError::Io(
                    "key.age does not match its MAC: it was replaced in the destination".into(),
                ));
            }
        }
        blocking(move || KeyFile::from_json(&bytes).map_err(dedup_error))
            .await
            .map(Some)
    }

    async fn write_key_file(
        repo: &Repo,
        destination: &Destination,
        file: &KeyFile,
    ) -> Result<(), StoreError> {
        let json = file.to_json().map_err(dedup_error)?;
        let mac = repo.crypto.meta_mac(KEY_MAC_NAME, &json).await;
        repo.put_plain(&key(KEY_FILE)?, json).await?;
        match mac {
            Some(mac) => {
                repo.objects
                    .put_bytes(&key(KEY_MAC_FILE)?, mac.into_bytes())
                    .await?;
            }
            None => {
                // No MAC key on this installation yet: a stale MAC would read as "replaced".
                tracing::info!(destination = %destination.id(), "key.age written without MAC: unlock the destination once");
                repo.objects.delete(&key(KEY_MAC_FILE)?).await?;
            }
        }
        let sealed_for = destination
            .encryption()
            .map(|e| e.key.as_str().to_owned())
            .unwrap_or_default();
        Self::record(
            repo,
            &Recorded {
                sealed_for,
                epochs: file.keys.iter().map(|k| k.key_id.clone()).collect(),
            },
        )
        .await?;
        tracing::info!(destination = %destination.id(), epochs = file.keys.len(), "key.age written");
        Ok(())
    }

    /// Whether a pack of the epoch `key` is in the destination (a segment names it). Every
    /// write ensures `key.age` holds its key before naming such a pack, so this is a proof
    /// that survives losing the local cache (and its `key_age` marker), unlike a row of it.
    async fn cache_has_epoch(repo: &Repo, key: KeyId) -> Result<bool, StoreError> {
        let cache = repo.cache.clone();
        blocking(move || lock(&cache).has_key(&key).map_err(dedup_error)).await
    }

    /// The key a write uses (ADR-013 §4): the one of the keychain (created the first time)
    /// and, when the repository encrypts, held by its `key.age`.
    pub(super) async fn write_key(
        &self,
        repo: &Repo,
        destination: &Destination,
    ) -> Result<DedupKey, DedupOpenError> {
        if !repo.crypto.encrypted {
            return self
                .d
                .keys
                .current_or_create()
                .await
                .map_err(DedupOpenError::Key);
        }
        let ours = match self.d.keys.current().await.map_err(DedupOpenError::Key)? {
            Some(key) => key,
            None => match Self::read_key_file(repo).await {
                // A repository of another installation (or of this one before its keychain
                // was wiped): its newest epoch comes back to the keychain.
                Ok(Some(file)) => {
                    let keys = file
                        .keys()
                        .map_err(|e| DedupOpenError::Key(e.to_string()))?;
                    let newest = keys
                        .into_iter()
                        .next()
                        .ok_or_else(|| DedupOpenError::Key("key.age is empty".into()))?;
                    self.d
                        .keys
                        .adopt(&newest)
                        .await
                        .map_err(DedupOpenError::Key)?;
                    self.d
                        .keys
                        .current()
                        .await
                        .map_err(DedupOpenError::Key)?
                        .ok_or_else(|| DedupOpenError::Key("the key was not kept".into()))?
                }
                Ok(None) => self
                    .d
                    .keys
                    .current_or_create()
                    .await
                    .map_err(DedupOpenError::Key)?,
                Err(StoreError::Locked(_)) => return Err(DedupOpenError::KeyLocked),
                Err(e) => return Err(e.into()),
            },
        };
        let id = ours.key_id().to_hex();
        let sealed_for = destination
            .encryption()
            .map(|e| e.key.as_str().to_owned())
            .unwrap_or_default();
        let recorded = match Self::recorded(repo).await? {
            Some(recorded) => Some(recorded),
            None => Self::marker(repo, &ours).await,
        };
        let holds_ours = recorded.as_ref().is_some_and(|r| r.epochs.contains(&id))
            || Self::cache_has_epoch(repo, ours.key_id()).await?;
        if holds_ours
            && recorded
                .as_ref()
                .is_some_and(|r| r.sealed_for == sealed_for)
        {
            if let Some(recorded) = &recorded {
                Self::write_marker(repo, &ours, recorded).await;
            }
            return Ok(ours);
        }
        // `key.age` must hold our key, sealed for the current key of the destination.
        let mut file = match Self::read_key_file(repo).await {
            Ok(Some(file)) => file,
            Ok(None) => KeyFile::default(),
            Err(StoreError::Locked(_)) if holds_ours => {
                // Only the new key of the destination is missing: the old one still opens
                // it. Sealed again for the new key when the identity is at hand.
                return Ok(ours);
            }
            Err(StoreError::Locked(_)) => return Err(DedupOpenError::KeyLocked),
            Err(e) => return Err(e.into()),
        };
        file.push(&ours, self.d.clock.now());
        Self::write_key_file(repo, destination, &file).await?;
        let epochs = match file.keys() {
            Ok(keys) => keys.iter().map(|k| k.key_id().to_hex()).collect(),
            Err(_) => Vec::new(),
        };
        Self::write_marker(repo, &ours, &Recorded { sealed_for, epochs }).await;
        Ok(ours)
    }

    /// See [`arka_application::storage::dedup::DedupRepositories::adopt_key`].
    pub(super) async fn adopt_key_impl(
        &self,
        destination: &Destination,
    ) -> Result<bool, StoreError> {
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) if repo.crypto.encrypted => repo,
            Ok(_) => return Ok(false),
            Err(e) => return Err(StoreError::Io(e.to_string())),
        };
        let Some(file) = Self::read_key_file(&repo).await? else {
            return Ok(false);
        };
        let keys = file.keys().map_err(dedup_error)?;
        let Some(newest) = keys.first() else {
            return Ok(false);
        };
        self.d.keys.adopt(newest).await.map_err(StoreError::Io)
    }

    /// The keys of every epoch this installation can use to check the chunks of `repo`:
    /// the one of the keychain and, with the identity at hand, those of `key.age`.
    pub(super) async fn epoch_keys(&self, repo: &Repo) -> HashMap<KeyId, Keys> {
        let mut out = HashMap::new();
        if let Ok(Some(key)) = self.d.keys.current().await {
            let keys = key.derive();
            out.insert(keys.key_id(), keys);
        }
        if repo.crypto.encrypted
            && repo.crypto.can_open().await
            && let Ok(Some(file)) = Self::read_key_file(repo).await
            && let Ok(keys) = file.keys()
        {
            for key in keys {
                let keys = key.derive();
                out.entry(keys.key_id()).or_insert(keys);
            }
        }
        out
    }
}
