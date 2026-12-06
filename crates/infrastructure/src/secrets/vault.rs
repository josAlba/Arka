//! One keychain item for every secret (macOS).
//!
//! macOS shows its permission sheet once per keychain item and app signature. With one
//! item per secret, opening the app and reading N secrets means N sheets. This decorator
//! keeps all of them in a single item, so a session asks at most once; the per-secret items
//! written by older versions are read and copied into the vault the first time they are
//! needed, and are ignored afterwards.
//!
//! The vault is a JSON object `{ "version": 1, "secrets": { "<reference>": "<secret>" } }`
//! stored in the OS credential store. It is only wired on macOS: the Windows Credential
//! Manager limits each credential to 1280 characters and the Secret Service of Linux does
//! not ask per item.
//!
//! A vault that could not be read (the user pressed "Deny", closed the sheet, or the keychain
//! is locked) is not asked again for [`DEFAULT_LOAD_BACKOFF`]: the app reads many different
//! secrets at start-up (health, space, monitors) and each one used to try again, which showed
//! one sheet after another. Writes (a user action) always try again.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::ports::{SecretError, SecretStore};
use arka_domain::inventory::SecretRef;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

/// The account of the vault inside the OS credential store.
pub const VAULT_ACCOUNT: &str = "arka-secrets-v1";

/// How long a vault that could not be read is left alone by reads.
pub const DEFAULT_LOAD_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// The persistent side of a vault (one credential in the OS store).
#[async_trait]
pub trait VaultBackend: Send + Sync + std::fmt::Debug {
    /// The contents of the vault, or `None` when it does not exist yet.
    async fn load(&self) -> Result<Option<String>, SecretError>;
    /// Creates or replaces the vault.
    async fn save(&self, contents: &str) -> Result<(), SecretError>;
}

/// The vault, as it is serialized.
#[derive(Debug, Serialize, Deserialize)]
struct VaultFile {
    version: u8,
    #[serde(default)]
    secrets: HashMap<String, String>,
}

impl Default for VaultFile {
    fn default() -> Self {
        Self {
            version: 1,
            secrets: HashMap::new(),
        }
    }
}

#[derive(Default)]
struct State {
    loaded: bool,
    secrets: HashMap<String, SecretString>,
    /// The last failed load and when it happened.
    failure: Option<(Instant, String)>,
}

/// A [`SecretStore`] that keeps every secret in one item of the OS store.
pub struct VaultSecretStore {
    backend: Arc<dyn VaultBackend>,
    /// The per-secret items of previous versions (and of older Arka builds).
    legacy: Arc<dyn SecretStore>,
    load_backoff: Duration,
    state: Mutex<State>,
}

impl std::fmt::Debug for VaultSecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultSecretStore").finish_non_exhaustive()
    }
}

fn copy(secret: &SecretString) -> SecretString {
    SecretString::from(secret.expose_secret().to_owned())
}

impl VaultSecretStore {
    #[must_use]
    pub fn new(backend: Arc<dyn VaultBackend>, legacy: Arc<dyn SecretStore>) -> Self {
        Self::with_load_backoff(backend, legacy, DEFAULT_LOAD_BACKOFF)
    }

    /// Like [`Self::new`]; a failed load is not retried by reads before `load_backoff`.
    #[must_use]
    pub fn with_load_backoff(
        backend: Arc<dyn VaultBackend>,
        legacy: Arc<dyn SecretStore>,
        load_backoff: Duration,
    ) -> Self {
        Self {
            backend,
            legacy,
            load_backoff,
            state: Mutex::new(State::default()),
        }
    }

    /// Loads the vault once. Reads (`retry = false`) do not ask the OS again while a recent
    /// load failed; writes do (the user asked for them).
    async fn load(&self, state: &mut State, retry: bool) -> Result<(), SecretError> {
        if state.loaded {
            return Ok(());
        }
        if !retry
            && let Some((at, message)) = &state.failure
            && at.elapsed() < self.load_backoff
        {
            return Err(SecretError::Unavailable(message.clone()));
        }
        match self.read_vault(state).await {
            Ok(()) => {
                state.failure = None;
                Ok(())
            }
            Err(e) => {
                state.failure = Some((Instant::now(), e.to_string()));
                Err(e)
            }
        }
    }

    async fn read_vault(&self, state: &mut State) -> Result<(), SecretError> {
        if let Some(contents) = self.backend.load().await? {
            let file: VaultFile = serde_json::from_str(&contents).map_err(|e| {
                SecretError::Unavailable(format!("the secret vault is damaged: {e}"))
            })?;
            if file.version != 1 {
                return Err(SecretError::Unavailable(format!(
                    "the secret vault has an unknown version ({})",
                    file.version
                )));
            }
            state.secrets = file
                .secrets
                .into_iter()
                .map(|(reference, secret)| (reference, SecretString::from(secret)))
                .collect();
        }
        state.loaded = true;
        Ok(())
    }

    async fn persist(&self, state: &State) -> Result<(), SecretError> {
        let file = VaultFile {
            version: 1,
            secrets: state
                .secrets
                .iter()
                .map(|(reference, secret)| (reference.clone(), secret.expose_secret().to_owned()))
                .collect(),
        };
        let contents = serde_json::to_string(&file).map_err(|e| {
            SecretError::Unavailable(format!("the secret vault cannot be serialized: {e}"))
        })?;
        self.backend.save(&contents).await
    }
}

#[async_trait]
impl SecretStore for VaultSecretStore {
    async fn put(&self, reference: &SecretRef, secret: &SecretString) -> Result<(), SecretError> {
        let mut state = self.state.lock().await;
        self.load(&mut state, true).await?;
        let previous = state
            .secrets
            .insert(reference.as_str().to_owned(), copy(secret));
        if let Err(e) = self.persist(&state).await {
            match previous {
                Some(previous) => {
                    state
                        .secrets
                        .insert(reference.as_str().to_owned(), previous);
                }
                None => {
                    state.secrets.remove(reference.as_str());
                }
            }
            return Err(e);
        }
        Ok(())
    }

    async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError> {
        let mut state = self.state.lock().await;
        self.load(&mut state, false).await?;
        if let Some(secret) = state.secrets.get(reference.as_str()) {
            return Ok(copy(secret));
        }
        match self.legacy.get(reference).await {
            Ok(secret) => {
                state
                    .secrets
                    .insert(reference.as_str().to_owned(), copy(&secret));
                // A read must not fail because the vault could not be written: the secret is
                // valid for this session and the next write tries again.
                if let Err(e) = self.persist(&state).await {
                    tracing::warn!(error = %e, "the secret vault could not be updated");
                }
                Ok(secret)
            }
            Err(e) => Err(e),
        }
    }

    async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
        let mut state = self.state.lock().await;
        self.load(&mut state, true).await?;
        let previous = state.secrets.remove(reference.as_str());
        if let Err(e) = self.persist(&state).await {
            if let Some(previous) = previous {
                state
                    .secrets
                    .insert(reference.as_str().to_owned(), previous);
            }
            return Err(e);
        }
        // The old per-secret item is no longer read; remove it when possible.
        if let Err(e) = self.legacy.delete(reference).await {
            tracing::debug!(error = %e, "the old per-secret keychain item could not be removed");
        }
        Ok(())
    }

    async fn exists(&self, reference: &SecretRef) -> Result<bool, SecretError> {
        let mut state = self.state.lock().await;
        self.load(&mut state, false).await?;
        if state.secrets.contains_key(reference.as_str()) {
            return Ok(true);
        }
        // Before the first write, the item may still be a per-secret one; `exists` reads
        // attributes only, so this does not prompt.
        self.legacy.exists(reference).await
    }
}

/// The vault in the OS credential store (`keyring`), under [`VAULT_ACCOUNT`].
#[derive(Debug, Clone)]
pub struct KeyringVault {
    service: String,
    account: String,
}

impl KeyringVault {
    #[must_use]
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            account: VAULT_ACCOUNT.to_owned(),
        }
    }

    #[cfg(not(target_os = "macos"))]
    async fn run<T, F>(&self, op: F) -> Result<T, SecretError>
    where
        T: Send + 'static,
        F: FnOnce(keyring::Entry) -> Result<T, SecretError> + Send + 'static,
    {
        let service = self.service.clone();
        let account = self.account.clone();
        tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(&service, &account)
                .map_err(|e| SecretError::Unavailable(e.to_string()))?;
            op(entry)
        })
        .await
        .map_err(|e| SecretError::Unavailable(format!("secret store task failed: {e}")))?
    }
}

#[async_trait]
impl VaultBackend for KeyringVault {
    #[cfg(target_os = "macos")]
    async fn load(&self) -> Result<Option<String>, SecretError> {
        let (service, account) = (self.service.clone(), self.account.clone());
        tokio::task::spawn_blocking(move || {
            super::keychain::read(&service, &account)?
                .map(|data| {
                    String::from_utf8(data).map_err(|_| {
                        SecretError::Unavailable("the secret vault is not UTF-8".to_owned())
                    })
                })
                .transpose()
        })
        .await
        .map_err(|e| SecretError::Unavailable(format!("secret store task failed: {e}")))?
    }

    /// Replaces the data without reading it first (`keyring` reads it: one more sheet).
    #[cfg(target_os = "macos")]
    async fn save(&self, contents: &str) -> Result<(), SecretError> {
        let (service, account) = (self.service.clone(), self.account.clone());
        let contents = SecretString::from(contents.to_owned());
        tokio::task::spawn_blocking(move || {
            super::keychain::write(&service, &account, contents.expose_secret().as_bytes())
        })
        .await
        .map_err(|e| SecretError::Unavailable(format!("secret store task failed: {e}")))?
    }

    #[cfg(not(target_os = "macos"))]
    async fn load(&self) -> Result<Option<String>, SecretError> {
        self.run(|entry| match entry.get_password() {
            Ok(contents) => Ok(Some(contents)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(SecretError::Unavailable(e.to_string())),
        })
        .await
    }

    #[cfg(not(target_os = "macos"))]
    async fn save(&self, contents: &str) -> Result<(), SecretError> {
        let contents = contents.to_owned();
        self.run(move |entry| {
            entry
                .set_password(&contents)
                .map_err(|e| SecretError::Unavailable(e.to_string()))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::secrets::MemorySecretStore;

    #[derive(Debug, Default)]
    struct MemoryVault {
        contents: StdMutex<Option<String>>,
        loads: AtomicUsize,
        saves: AtomicUsize,
        /// Reads fail as if the user had denied the keychain sheet.
        denied: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl VaultBackend for MemoryVault {
        async fn load(&self) -> Result<Option<String>, SecretError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            if self.denied.load(Ordering::SeqCst) {
                return Err(SecretError::Unavailable("denied".to_owned()));
            }
            Ok(self
                .contents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone())
        }

        async fn save(&self, contents: &str) -> Result<(), SecretError> {
            self.saves.fetch_add(1, Ordering::SeqCst);
            *self
                .contents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(contents.to_owned());
            Ok(())
        }
    }

    /// A legacy store that tells reads and existence checks apart.
    #[derive(Debug, Default)]
    struct CountingLegacy {
        inner: MemorySecretStore,
        gets: AtomicUsize,
        exists: AtomicUsize,
    }

    #[async_trait]
    impl SecretStore for CountingLegacy {
        async fn put(
            &self,
            reference: &SecretRef,
            secret: &SecretString,
        ) -> Result<(), SecretError> {
            self.inner.put(reference, secret).await
        }

        async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            self.inner.get(reference).await
        }

        async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
            self.inner.delete(reference).await
        }

        async fn exists(&self, _reference: &SecretRef) -> Result<bool, SecretError> {
            self.exists.fetch_add(1, Ordering::SeqCst);
            Ok(true)
        }
    }

    fn reference(name: &str) -> SecretRef {
        SecretRef::new(format!("arka/test/{name}")).unwrap()
    }

    #[tokio::test]
    async fn one_item_holds_every_secret_and_is_loaded_once() {
        let backend = Arc::new(MemoryVault::default());
        let legacy = Arc::new(MemorySecretStore::new());
        let store = VaultSecretStore::new(backend.clone(), legacy);
        for name in ["a", "b", "c"] {
            store
                .put(&reference(name), &SecretString::from(name))
                .await
                .unwrap();
        }
        for name in ["a", "b", "c"] {
            assert_eq!(
                store.get(&reference(name)).await.unwrap().expose_secret(),
                name
            );
        }
        assert_eq!(backend.loads.load(Ordering::SeqCst), 1);
        let contents = backend
            .contents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap();
        assert!(contents.contains("\"arka/test/a\""));
        assert!(contents.contains("\"arka/test/c\""));
    }

    #[tokio::test]
    async fn old_per_secret_items_are_migrated_on_first_read() {
        let backend = Arc::new(MemoryVault::default());
        let legacy = Arc::new(MemorySecretStore::new());
        legacy.insert("arka/test/old", "legacy");
        let store = VaultSecretStore::new(backend.clone(), legacy);
        assert_eq!(
            store.get(&reference("old")).await.unwrap().expose_secret(),
            "legacy"
        );
        assert_eq!(
            store.get(&reference("old")).await.unwrap().expose_secret(),
            "legacy"
        );
        assert_eq!(backend.saves.load(Ordering::SeqCst), 1);
        assert!(
            backend
                .contents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_deref()
                .is_some_and(|c| c.contains("\"arka/test/old\":\"legacy\""))
        );
    }

    #[tokio::test]
    async fn existence_uses_the_legacy_attributes_not_its_secret() {
        let backend = Arc::new(MemoryVault::default());
        let legacy = Arc::new(CountingLegacy::default());
        let store = VaultSecretStore::new(backend, legacy.clone());
        assert!(store.exists(&reference("remembered")).await.unwrap());
        assert_eq!(legacy.exists.load(Ordering::SeqCst), 1);
        assert_eq!(legacy.gets.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_denied_vault_is_not_asked_again_by_every_read() {
        let backend = Arc::new(MemoryVault::default());
        backend.denied.store(true, Ordering::SeqCst);
        let legacy = Arc::new(CountingLegacy::default());
        let store = VaultSecretStore::new(backend.clone(), legacy.clone());
        // Start-up: many different secrets are read and checked one after another.
        for name in ["a", "b", "c", "d", "e", "f", "g"] {
            assert!(matches!(
                store.get(&reference(name)).await,
                Err(SecretError::Unavailable(_))
            ));
            assert!(store.exists(&reference(name)).await.is_err());
        }
        assert_eq!(backend.loads.load(Ordering::SeqCst), 1);
        // Nothing falls through to the per-secret items either.
        assert_eq!(legacy.gets.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn reads_try_again_after_the_backoff_and_writes_at_once() {
        let backend = Arc::new(MemoryVault::default());
        backend.denied.store(true, Ordering::SeqCst);
        let store = VaultSecretStore::with_load_backoff(
            backend.clone(),
            Arc::new(MemorySecretStore::new()),
            Duration::ZERO,
        );
        assert!(store.get(&reference("a")).await.is_err());
        assert!(store.get(&reference("a")).await.is_err());
        assert_eq!(backend.loads.load(Ordering::SeqCst), 2);

        let store = VaultSecretStore::new(backend.clone(), Arc::new(MemorySecretStore::new()));
        assert!(store.get(&reference("a")).await.is_err());
        backend.denied.store(false, Ordering::SeqCst);
        // A write is a user action: it asks again despite the recent failure.
        store
            .put(&reference("a"), &SecretString::from("one"))
            .await
            .unwrap();
        assert_eq!(
            store.get(&reference("a")).await.unwrap().expose_secret(),
            "one"
        );
    }

    #[tokio::test]
    async fn a_damaged_vault_is_reported() {
        let backend = Arc::new(MemoryVault::default());
        *backend
            .contents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some("not json".to_owned());
        let store = VaultSecretStore::new(backend, Arc::new(MemorySecretStore::new()));
        assert!(matches!(
            store.get(&reference("a")).await,
            Err(SecretError::Unavailable(_))
        ));
    }
}
