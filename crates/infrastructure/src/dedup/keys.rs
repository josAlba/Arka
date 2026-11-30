//! The deduplication key of this installation (ADR-013 §4): 32 random bytes in the keychain
//! (`arka/dedup/key`), created the first time a deduplicated version is written. Writing
//! needs it (chunk ids and cut points); reading only uses it to check the chunks.

use std::sync::Arc;

use arka_application::ports::{SecretError, SecretStore};
use arka_dedup::DedupKey;
use arka_domain::inventory::SecretRef;
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::Mutex;

/// The reference of the key in the keychain.
pub const DEDUP_KEY_SECRET: &str = "arka/dedup/key";

/// See the module docs.
pub struct KeychainDedupKeys {
    secrets: Arc<dyn SecretStore>,
    cached: Mutex<Option<DedupKey>>,
}

impl std::fmt::Debug for KeychainDedupKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeychainDedupKeys").finish_non_exhaustive()
    }
}

fn reference() -> Result<SecretRef, String> {
    SecretRef::new(DEDUP_KEY_SECRET).map_err(|e| e.to_string())
}

impl KeychainDedupKeys {
    #[must_use]
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            cached: Mutex::new(None),
        }
    }

    /// The key, if this installation has one (never creates it).
    pub async fn current(&self) -> Result<Option<DedupKey>, String> {
        let mut cached = self.cached.lock().await;
        if let Some(key) = cached.as_ref() {
            return Ok(Some(key.clone()));
        }
        match self.secrets.get(&reference()?).await {
            Ok(secret) => {
                let bytes = arka_dedup::hex::decode_array::<32>(secret.expose_secret().trim())
                    .ok_or_else(|| "the deduplication key in the keychain is damaged".to_owned())?;
                let key = DedupKey::from_bytes(bytes);
                *cached = Some(key.clone());
                Ok(Some(key))
            }
            Err(SecretError::NotFound(_)) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Takes `key` (read from the `key.age` of a destination that encrypts) as the key of
    /// this installation when it has none (SDD §16.4). `false`: it already had one (that
    /// one stays: another epoch).
    pub async fn adopt(&self, key: &DedupKey) -> Result<bool, String> {
        if self.current().await?.is_some() {
            return Ok(false);
        }
        let mut cached = self.cached.lock().await;
        if cached.is_some() {
            return Ok(false);
        }
        let secret = SecretString::from(arka_dedup::hex::encode(key.as_bytes()));
        self.secrets
            .put(&reference()?, &secret)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(key_id = %key.key_id(), "deduplication key adopted from a destination");
        *cached = Some(key.clone());
        Ok(true)
    }

    /// The key, created (a new epoch) if this installation has none yet.
    pub async fn current_or_create(&self) -> Result<DedupKey, String> {
        if let Some(key) = self.current().await? {
            return Ok(key);
        }
        let mut cached = self.cached.lock().await;
        if let Some(key) = cached.as_ref() {
            return Ok(key.clone());
        }
        let key = DedupKey::generate().map_err(|e| e.to_string())?;
        let secret = SecretString::from(arka_dedup::hex::encode(key.as_bytes()));
        self.secrets
            .put(&reference()?, &secret)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(key_id = %key.key_id(), "deduplication key created");
        *cached = Some(key.clone());
        Ok(key)
    }
}
