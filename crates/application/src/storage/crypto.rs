//! Encryption of the copies of a destination with `age` (SDD §16.1, ADR-011 §7): the ports,
//! the files the keys live in and the key ring of this session.
//!
//! - Every destination that encrypts has an **identity** (one or more X25519 keys, the
//!   newest first) kept **inside the destination**, sealed twice with scrypt: with the
//!   password (`.arka/keys/identity.age`) and with the recovery key
//!   (`.arka/keys/identity.recovery.age`). The public keys go to `arka.db` and, as an `age`
//!   recipients file, to `.arka/keys/recipients.txt`.
//! - Copies are encrypted with the **public** key: scheduled copies never need the password.
//! - Reading an encrypted copy needs the identity unlocked: [`DestinationKeys`] keeps it in
//!   memory for a while after the user typed the password (or reads the password from the
//!   keychain when the user asked to remember it).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use arka_domain::inventory::SecretRef;
use arka_domain::shared::{DestinationId, Sha256};
use arka_domain::storage::{AgeRecipient, Destination, KeyId};
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use thiserror::Error;

use crate::error::{AppError, CryptoProblem};
use crate::ports::{Clock, DestinationStore, SecretError, SecretStore, StoreError};

/// The identity sealed with the password.
pub const IDENTITY_FILE: &str = "keys/identity.age";
/// The identity sealed with the recovery key.
pub const RECOVERY_FILE: &str = "keys/identity.recovery.age";
/// The public keys, as an `age` recipients file (`age -R`).
pub const RECIPIENTS_FILE: &str = "keys/recipients.txt";

/// The suffix of the MAC next to a metadata file sealed to the public key
/// (`config/arka-config.xml.age.mac`, `key.age.mac`; format §3.1).
pub const MAC_SUFFIX: &str = ".mac";

/// How long an identity stays unlocked after its last use.
pub const UNLOCK_TTL_MINUTES: i64 = 30;

/// An unlocked `age` identity: the text of an identity file (`AGE-SECRET-KEY-1…` lines, the
/// newest key first). Never logged, never stored in clear.
#[derive(Clone)]
pub struct UnlockedIdentity(SecretString);

impl UnlockedIdentity {
    #[must_use]
    pub const fn new(text: SecretString) -> Self {
        Self(text)
    }

    #[must_use]
    pub const fn secret(&self) -> &SecretString {
        &self.0
    }
}

impl std::fmt::Debug for UnlockedIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnlockedIdentity(…)")
    }
}

/// A key that authenticates the metadata of a destination (derived from one key of its
/// identity): its hex form. Never logged.
#[derive(Clone)]
pub struct MetaMacKey(SecretString);

impl MetaMacKey {
    #[must_use]
    pub const fn new(hex: SecretString) -> Self {
        Self(hex)
    }

    #[must_use]
    pub const fn secret(&self) -> &SecretString {
        &self.0
    }
}

impl std::fmt::Debug for MetaMacKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MetaMacKey(…)")
    }
}

/// What the MAC of a metadata file says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacCheck {
    /// It matches: the file was written by someone with the identity (or its MAC key).
    Valid,
    /// There is none: written by an Arka before the MACs (accepted, with a warning).
    Missing,
    /// It does not match: the file was replaced.
    Invalid,
}

/// A key just generated.
#[derive(Debug, Clone)]
pub struct NewKey {
    pub recipient: AgeRecipient,
    pub key: KeyId,
    pub identity: UnlockedIdentity,
}

/// Why the encryption failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CryptoError {
    /// The password (or recovery key) does not open the identity.
    #[error("wrong password")]
    WrongPassword,
    /// Not a valid recovery key (unknown word or wrong checksum).
    #[error("invalid recovery key")]
    InvalidRecoveryKey,
    /// The file is not what it should be (not `age`, damaged, no key opens it).
    #[error("malformed: {0}")]
    Malformed(String),
    #[error("i/o: {0}")]
    Io(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Internal(String),
}

impl From<CryptoError> for StoreError {
    fn from(e: CryptoError) -> Self {
        match e {
            CryptoError::Io(m) => Self::Io(m),
            CryptoError::Cancelled => Self::Io("cancelled".into()),
            other => Self::Io(other.to_string()),
        }
    }
}

impl From<CryptoError> for AppError {
    fn from(e: CryptoError) -> Self {
        match e {
            CryptoError::WrongPassword => Self::Crypto(CryptoProblem::WrongPassword),
            CryptoError::InvalidRecoveryKey => Self::Crypto(CryptoProblem::InvalidRecoveryKey),
            other => Self::Internal(other.to_string()),
        }
    }
}

/// `age` (SDD §11.1 `Encryptor`). The CPU work (scrypt, ChaCha20-Poly1305, hashing) runs
/// off the async runtime in the adapter.
#[async_trait]
pub trait Encryptor: Send + Sync {
    /// A new recovery key: 24 words (BIP-39, 256 bits).
    fn recovery_key(&self) -> SecretString;
    /// The canonical form of a recovery key typed by the user (lower case, single spaces),
    /// or [`CryptoError::InvalidRecoveryKey`].
    fn normalize_recovery_key(&self, raw: &SecretString) -> Result<SecretString, CryptoError>;
    /// A random secret (the password of the secrets of a configuration snapshot).
    fn random_secret(&self) -> SecretString;
    /// A new X25519 key.
    async fn new_key(&self) -> Result<NewKey, CryptoError>;
    /// The keys of an identity, the newest first.
    fn keys_of(
        &self,
        identity: &UnlockedIdentity,
    ) -> Result<Vec<(KeyId, AgeRecipient)>, CryptoError>;
    /// `newest` followed by the keys of `older` (a rotation, a re-activation).
    fn combine(&self, newest: &UnlockedIdentity, older: &UnlockedIdentity) -> UnlockedIdentity;
    /// Seals an identity with a passphrase (scrypt, like `age -p`).
    async fn seal_identity(
        &self,
        identity: &UnlockedIdentity,
        passphrase: &SecretString,
    ) -> Result<Vec<u8>, CryptoError>;
    /// Opens a sealed identity ([`CryptoError::WrongPassword`]).
    async fn open_identity(
        &self,
        sealed: &[u8],
        passphrase: &SecretString,
    ) -> Result<UnlockedIdentity, CryptoError>;
    /// Encrypts `input` to `to` into `output` (streaming). Returns the SHA-256 of `output`.
    async fn encrypt_file(
        &self,
        to: &AgeRecipient,
        input: &Path,
        output: &Path,
    ) -> Result<Sha256, CryptoError>;
    /// Decrypts `input` into `output` (streaming). Returns the SHA-256 of the clear file.
    async fn decrypt_file(
        &self,
        with: &UnlockedIdentity,
        input: &Path,
        output: &Path,
    ) -> Result<Sha256, CryptoError>;
    async fn encrypt_bytes(
        &self,
        to: &AgeRecipient,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoError>;
    async fn decrypt_bytes(
        &self,
        with: &UnlockedIdentity,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, CryptoError>;
    /// The MAC keys of an identity, one per key, the newest first (format §3.1).
    fn meta_mac_keys(&self, identity: &UnlockedIdentity) -> Vec<MetaMacKey>;
    /// The text of `<name>.mac` for `bytes`.
    fn meta_mac(&self, key: &MetaMacKey, name: &str, bytes: &[u8]) -> String;
    /// Whether `mac` (the content of `<name>.mac`) authenticates `bytes` with a key of
    /// `identity`.
    fn verify_meta_mac(
        &self,
        identity: &UnlockedIdentity,
        name: &str,
        bytes: &[u8],
        mac: &[u8],
    ) -> bool;
}

/// Checks the MAC of a metadata file (`mac`: the content of `<name>.mac`, if any).
#[must_use]
pub fn check_meta_mac(
    encryptor: &dyn Encryptor,
    identity: &UnlockedIdentity,
    name: &str,
    bytes: &[u8],
    mac: Option<&[u8]>,
) -> MacCheck {
    match mac {
        None => MacCheck::Missing,
        Some(mac) if encryptor.verify_meta_mac(identity, name, bytes, mac) => MacCheck::Valid,
        Some(_) => MacCheck::Invalid,
    }
}

/// The keychain entry of the MAC key of a destination: the scheduled snapshots are written
/// without the password, so the key of the newest identity is kept here whenever the
/// identity is at hand.
pub fn mac_key_ref(destination: DestinationId) -> Result<SecretRef, AppError> {
    Ok(SecretRef::new(format!(
        "arka/destination/{destination}/meta-mac"
    ))?)
}

/// Writes a metadata file and its MAC (`key`: `None` when this installation has no MAC key
/// yet; then a stale MAC is removed so the file reads as "without MAC", not "replaced").
pub async fn write_authenticated(
    store: &dyn DestinationStore,
    encryptor: &dyn Encryptor,
    key: Option<&MetaMacKey>,
    name: &str,
    bytes: Vec<u8>,
) -> Result<(), StoreError> {
    let mac_name = format!("{name}{MAC_SUFFIX}");
    match key {
        Some(key) => {
            let mac = encryptor.meta_mac(key, name, &bytes);
            store.write_meta(name, bytes).await?;
            store.write_meta(&mac_name, mac.into_bytes()).await
        }
        None => {
            store.write_meta(name, bytes).await?;
            store.remove_meta(&mac_name).await
        }
    }
}

/// What the user typed to open the identity of a destination.
#[derive(Debug, Clone)]
pub enum Credential {
    Password(SecretString),
    RecoveryKey(SecretString),
}

impl Credential {
    #[must_use]
    pub const fn is_recovery_key(&self) -> bool {
        matches!(self, Self::RecoveryKey(_))
    }
}

/// The keychain entry of a remembered password ("Recordar en el llavero", off by default).
pub fn remembered_ref(destination: DestinationId) -> Result<SecretRef, AppError> {
    Ok(SecretRef::new(format!(
        "arka/destination/{destination}/encryption"
    ))?)
}

/// The text of `recipients.txt` (comments and one recipient per line, the current first).
#[must_use]
pub fn recipients_file(name: &str, keys: &[(KeyId, AgeRecipient)]) -> Vec<u8> {
    let mut out = format!(
        "# Arka · claves públicas del destino \"{name}\" (age -R recipients.txt)\n# La primera \
         es la actual.\n"
    );
    for (key, recipient) in keys {
        out.push_str(&format!("# clave {key}\n{}\n", recipient.as_str()));
    }
    out.into_bytes()
}

/// The identities unlocked in this session, by destination.
pub struct DestinationKeys {
    encryptor: Arc<dyn Encryptor>,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
    unlocked: Mutex<HashMap<DestinationId, (UnlockedIdentity, Timestamp)>>,
    /// Destinations whose password is in the keychain. Kept in memory so `ListDestinations`
    /// never asks the keychain (the commands that remember or forget update it; it is seeded
    /// once at start-up).
    remembered: Mutex<HashSet<DestinationId>>,
}

impl std::fmt::Debug for DestinationKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DestinationKeys").finish_non_exhaustive()
    }
}

impl DestinationKeys {
    #[must_use]
    pub fn new(
        encryptor: Arc<dyn Encryptor>,
        secrets: Arc<dyn SecretStore>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            encryptor,
            secrets,
            clock,
            unlocked: Mutex::new(HashMap::new()),
            remembered: Mutex::new(HashSet::new()),
        }
    }

    #[must_use]
    pub fn encryptor(&self) -> &Arc<dyn Encryptor> {
        &self.encryptor
    }

    fn map(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<DestinationId, (UnlockedIdentity, Timestamp)>> {
        self.unlocked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `identity` unlocked for a while.
    pub fn put(&self, destination: DestinationId, identity: UnlockedIdentity) {
        let until = self.clock.now() + SignedDuration::from_mins(UNLOCK_TTL_MINUTES);
        self.map().insert(destination, (identity, until));
    }

    /// [`Self::put`] and keeps the MAC key of its newest key in the keychain (best effort),
    /// so the metadata written later without the password is authenticated too.
    pub async fn keep(&self, destination: DestinationId, identity: UnlockedIdentity) {
        self.keep_mac_key(destination, &identity).await;
        self.put(destination, identity);
    }

    async fn keep_mac_key(&self, destination: DestinationId, identity: &UnlockedIdentity) {
        let Some(key) = self.encryptor.meta_mac_keys(identity).into_iter().next() else {
            return;
        };
        let Ok(reference) = mac_key_ref(destination) else {
            return;
        };
        if let Ok(kept) = self.secrets.get(&reference).await
            && kept.expose_secret() == key.secret().expose_secret()
        {
            return;
        }
        if let Err(e) = self.secrets.put(&reference, key.secret()).await {
            tracing::warn!(destination = %destination, error = %e, "MAC key not kept in the keychain");
        }
    }

    /// The MAC key to authenticate what is written to `destination` now: from the identity
    /// if it is unlocked, otherwise the one kept in the keychain (`None`: never unlocked on
    /// this installation).
    pub async fn mac_key(&self, destination: DestinationId) -> Option<MetaMacKey> {
        if let Some(identity) = self.cached(destination) {
            return self.encryptor.meta_mac_keys(&identity).into_iter().next();
        }
        let reference = mac_key_ref(destination).ok()?;
        self.secrets.get(&reference).await.ok().map(MetaMacKey::new)
    }

    /// Locks it again ("Bloquear").
    pub fn forget(&self, destination: DestinationId) {
        self.map().remove(&destination);
    }

    /// Unlocked in memory now (not counting a remembered password).
    #[must_use]
    pub fn is_unlocked(&self, destination: DestinationId) -> bool {
        self.cached(destination).is_some()
    }

    fn cached(&self, destination: DestinationId) -> Option<UnlockedIdentity> {
        let now = self.clock.now();
        let mut map = self.map();
        match map.get_mut(&destination) {
            Some((identity, until)) if *until > now => {
                *until = now + SignedDuration::from_mins(UNLOCK_TTL_MINUTES);
                Some(identity.clone())
            }
            Some(_) => {
                map.remove(&destination);
                None
            }
            None => None,
        }
    }

    /// The password is in the keychain. In memory: listing destinations never asks the
    /// keychain or reads the password (the commands that remember or forget it keep this set
    /// up to date, and [`Self::seed_remembered`] fills it once at start-up).
    #[must_use]
    pub fn is_remembered(&self, destination: DestinationId) -> bool {
        self.remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&destination)
    }

    /// Forgets the in-memory flag (the secret itself is deleted by the caller).
    pub fn forget_remembered(&self, destination: DestinationId) {
        self.remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&destination);
    }

    /// Fills the in-memory set from the keychain once (at start-up): only the presence of the
    /// item is asked, never its secret. Best effort.
    pub async fn seed_remembered(&self, destinations: &[DestinationId]) {
        let mut seen = HashSet::new();
        for destination in destinations.iter().copied() {
            if !seen.insert(destination) {
                continue;
            }
            let Ok(reference) = remembered_ref(destination) else {
                continue;
            };
            if self.secrets.exists(&reference).await.unwrap_or(false) {
                self.remembered
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(destination);
            }
        }
    }

    /// The unlocked identity of `destination`, if the user unlocked it or asked to remember
    /// its password. `Ok(None)`: locked (the caller answers `destination_locked`).
    pub async fn identity(
        &self,
        destination: &Destination,
        store: &dyn DestinationStore,
    ) -> Result<Option<UnlockedIdentity>, AppError> {
        if let Some(identity) = self.cached(destination.id()) {
            return Ok(Some(identity));
        }
        let reference = remembered_ref(destination.id())?;
        let password = match self.secrets.get(&reference).await {
            Ok(password) => password,
            Err(SecretError::NotFound(_)) => return Ok(None),
            Err(e) => {
                tracing::debug!(destination = %destination.id(), error = %e, "keychain not read");
                return Ok(None);
            }
        };
        match self.open(store, &Credential::Password(password)).await {
            Ok(identity) => {
                self.keep(destination.id(), identity.clone()).await;
                Ok(Some(identity))
            }
            Err(AppError::Crypto(CryptoProblem::WrongPassword)) => {
                tracing::warn!(destination = %destination.id(), "the remembered password no longer opens the keys");
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// Like [`Self::identity`] but `destination_locked` when it is locked.
    pub async fn require(
        &self,
        destination: &Destination,
        store: &dyn DestinationStore,
    ) -> Result<UnlockedIdentity, AppError> {
        self.identity(destination, store)
            .await?
            .ok_or_else(|| AppError::Crypto(CryptoProblem::Locked(destination.id().to_string())))
    }

    /// Opens the identity kept in the destination with a password or the recovery key.
    pub async fn open(
        &self,
        store: &dyn DestinationStore,
        credential: &Credential,
    ) -> Result<UnlockedIdentity, AppError> {
        let (file, passphrase) = match credential {
            Credential::Password(p) => (IDENTITY_FILE, p.clone()),
            Credential::RecoveryKey(k) => {
                (RECOVERY_FILE, self.encryptor.normalize_recovery_key(k)?)
            }
        };
        let sealed = store
            .read_meta(file)
            .await?
            .ok_or(AppError::Crypto(CryptoProblem::KeysMissing))?;
        Ok(self.encryptor.open_identity(&sealed, &passphrase).await?)
    }

    /// Opens the identity, keeps it unlocked and, if asked, remembers the password in the
    /// keychain (a recovery key is never remembered).
    pub async fn unlock(
        &self,
        destination: &Destination,
        store: &dyn DestinationStore,
        credential: &Credential,
        remember: bool,
    ) -> Result<UnlockedIdentity, AppError> {
        let identity = self.open(store, credential).await?;
        self.keep(destination.id(), identity.clone()).await;
        if let Credential::Password(password) = credential {
            self.remember(destination.id(), password, remember).await?;
        }
        Ok(identity)
    }

    /// Stores (or deletes) the remembered password.
    pub async fn remember(
        &self,
        destination: DestinationId,
        password: &SecretString,
        remember: bool,
    ) -> Result<(), AppError> {
        let reference = remembered_ref(destination)?;
        let keep = remember && !password.expose_secret().is_empty();
        if keep {
            self.secrets.put(&reference, password).await?;
        } else {
            self.secrets.delete(&reference).await?;
        }
        let mut remembered = self
            .remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if keep {
            remembered.insert(destination);
        } else {
            remembered.remove(&destination);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use secrecy::{ExposeSecret, SecretString};

    use super::*;
    use crate::storage::testing::FakeEncryptor;
    use crate::testing::{FixedClock, MemorySecretStore, MemoryStorage};

    #[test]
    fn remembered_is_kept_in_memory_and_seeded_once() {
        futures::executor::block_on(async {
            let secrets = Arc::new(MemorySecretStore::default());
            let keys = DestinationKeys::new(
                Arc::new(FakeEncryptor::new(Arc::new(MemoryStorage::default()))),
                secrets.clone(),
                Arc::new(FixedClock::default()),
            );
            let id = DestinationId::new();
            assert!(!keys.is_remembered(id));
            keys.remember(id, &SecretString::from("pw"), true)
                .await
                .unwrap();
            assert!(keys.is_remembered(id), "no keychain read is needed");
            assert_eq!(
                secrets
                    .get(&remembered_ref(id).unwrap())
                    .await
                    .unwrap()
                    .expose_secret(),
                "pw"
            );

            // A password of a previous session is seeded from the keychain once.
            let other = DestinationId::new();
            secrets
                .put(&remembered_ref(other).unwrap(), &SecretString::from("old"))
                .await
                .unwrap();
            assert!(!keys.is_remembered(other), "not seeded yet");
            keys.seed_remembered(&[id, other]).await;
            assert!(keys.is_remembered(id));
            assert!(keys.is_remembered(other));

            // Forgetting clears the in-memory flag and the secret.
            keys.remember(id, &SecretString::from(""), false)
                .await
                .unwrap();
            assert!(!keys.is_remembered(id));
        });
    }
}
