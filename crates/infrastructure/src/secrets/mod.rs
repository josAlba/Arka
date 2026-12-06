//! Secret stores (SDD §16): the credential store of the operating system and an in-memory
//! store for tests.
//!
//! Only [`SecretRef`]s are persisted by the app; the secrets themselves live in the OS store
//! under the service `Arka` with the reference as account name:
//! - macOS: the login keychain (generic password, service `Arka`, account = reference);
//! - Windows: the Credential Manager (generic credential `<reference>.Arka`, UTF-16, at most
//!   1280 characters: passwords and passphrases only, never key files);
//! - Linux: the Secret Service of the desktop (GNOME Keyring, KWallet) over D-Bus, so the
//!   secrets survive a reboot; it must be installed and unlocked.

mod caching;
#[cfg(target_os = "macos")]
mod keychain;
mod vault;

pub use caching::{CachingSecretStore, DEFAULT_ERROR_BACKOFF};
pub use vault::{
    DEFAULT_LOAD_BACKOFF, KeyringVault, VAULT_ACCOUNT, VaultBackend, VaultSecretStore,
};

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use arka_application::ports::{SecretError, SecretStore};
use arka_domain::inventory::SecretRef;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

/// Service (keychain) / target suffix (Credential Manager) of every Arka secret.
pub const KEYCHAIN_SERVICE: &str = "Arka";

/// The credential store of the OS (crate `keyring`). Every call runs in `spawn_blocking`
/// because the store may block (e.g. while macOS asks the user for permission).
#[derive(Debug, Clone)]
pub struct OsSecretStore {
    service: String,
}

/// The name the store had while Arka only ran on macOS.
pub type KeychainSecretStore = OsSecretStore;

impl Default for OsSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_os = "macos"))]
fn unavailable(e: &keyring::Error) -> SecretError {
    SecretError::Unavailable(e.to_string())
}

impl OsSecretStore {
    /// Service [`KEYCHAIN_SERVICE`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_service(KEYCHAIN_SERVICE)
    }

    /// Another service name (tests).
    #[must_use]
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    #[cfg(target_os = "macos")]
    fn names(&self, reference: &SecretRef) -> (String, String) {
        (self.service.clone(), reference.as_str().to_owned())
    }

    #[cfg(not(target_os = "macos"))]
    async fn run<T, F>(&self, reference: &SecretRef, op: F) -> Result<T, SecretError>
    where
        T: Send + 'static,
        F: FnOnce(keyring::Entry) -> Result<T, SecretError> + Send + 'static,
    {
        let service = self.service.clone();
        let account = reference.as_str().to_owned();
        tokio::task::spawn_blocking(move || {
            let entry = keyring::Entry::new(&service, &account).map_err(|e| unavailable(&e))?;
            op(entry)
        })
        .await
        .map_err(|e| SecretError::Unavailable(format!("secret store task failed: {e}")))?
    }
}

#[async_trait]
impl SecretStore for OsSecretStore {
    async fn put(&self, reference: &SecretRef, secret: &SecretString) -> Result<(), SecretError> {
        let secret = SecretString::from(secret.expose_secret().to_owned());
        #[cfg(target_os = "macos")]
        {
            // Without reading the old secret first (`keyring` does): no extra sheet.
            let (service, account) = self.names(reference);
            return blocking(move || {
                keychain::write(&service, &account, secret.expose_secret().as_bytes())
            })
            .await;
        }
        #[cfg(not(target_os = "macos"))]
        self.run(reference, move |entry| {
            entry
                .set_password(secret.expose_secret())
                .map_err(|e| unavailable(&e))
        })
        .await
    }

    async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError> {
        let name = reference.to_string();
        #[cfg(target_os = "macos")]
        {
            let (service, account) = self.names(reference);
            return blocking(move || match keychain::read(&service, &account)? {
                Some(data) => String::from_utf8(data)
                    .map(SecretString::from)
                    .map_err(|_| SecretError::Unavailable(format!("{name} is not UTF-8"))),
                None => Err(SecretError::NotFound(name)),
            })
            .await;
        }
        #[cfg(not(target_os = "macos"))]
        self.run(reference, move |entry| match entry.get_password() {
            Ok(secret) => Ok(SecretString::from(secret)),
            Err(keyring::Error::NoEntry) => Err(SecretError::NotFound(name)),
            Err(e) => Err(unavailable(&e)),
        })
        .await
    }

    async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
        #[cfg(target_os = "macos")]
        {
            // `keyring` reads the secret before deleting it (a sheet); `SecItemDelete` does not.
            let (service, account) = self.names(reference);
            return blocking(move || keychain::delete(&service, &account)).await;
        }
        #[cfg(not(target_os = "macos"))]
        self.run(reference, |entry| match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(unavailable(&e)),
        })
        .await
    }

    /// macOS: look the item up by its attributes, never by its data. The permission sheet
    /// only appears when the secret is read, so "is a password saved?" is free.
    async fn exists(&self, reference: &SecretRef) -> Result<bool, SecretError> {
        #[cfg(target_os = "macos")]
        {
            let (service, account) = self.names(reference);
            return blocking(move || keychain::exists(&service, &account)).await;
        }
        #[cfg(not(target_os = "macos"))]
        {
            match self.get(reference).await {
                Ok(_) => Ok(true),
                Err(SecretError::NotFound(_)) => Ok(false),
                Err(e) => Err(e),
            }
        }
    }
}

/// Runs a blocking keychain call (macOS may wait for the user on its sheet).
#[cfg(target_os = "macos")]
async fn blocking<T, F>(op: F) -> Result<T, SecretError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, SecretError> + Send + 'static,
{
    tokio::task::spawn_blocking(op)
        .await
        .map_err(|e| SecretError::Unavailable(format!("secret store task failed: {e}")))?
}

/// An in-memory [`SecretStore`] (tests and previews). Not persistent.
#[derive(Default)]
pub struct MemorySecretStore {
    secrets: Mutex<HashMap<String, SecretString>>,
}

impl std::fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemorySecretStore")
            .field("secrets", &self.len())
            .finish()
    }
}

impl MemorySecretStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, SecretString>> {
        self.secrets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stores a secret synchronously (seeding).
    pub fn insert(&self, reference: &str, secret: &str) {
        self.lock()
            .insert(reference.to_owned(), SecretString::from(secret.to_owned()));
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn put(&self, reference: &SecretRef, secret: &SecretString) -> Result<(), SecretError> {
        self.lock().insert(
            reference.as_str().to_owned(),
            SecretString::from(secret.expose_secret().to_owned()),
        );
        Ok(())
    }

    async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError> {
        self.lock()
            .get(reference.as_str())
            .map(|s| SecretString::from(s.expose_secret().to_owned()))
            .ok_or_else(|| SecretError::NotFound(reference.to_string()))
    }

    async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
        self.lock().remove(reference.as_str());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn contract(store: &dyn SecretStore) {
        let reference = SecretRef::new(format!("arka/test/{}", uuid::Uuid::now_v7())).unwrap();
        assert!(matches!(
            store.get(&reference).await.unwrap_err(),
            SecretError::NotFound(_)
        ));
        store
            .put(&reference, &SecretString::from("first"))
            .await
            .unwrap();
        store
            .put(&reference, &SecretString::from("second"))
            .await
            .unwrap();
        assert_eq!(
            store.get(&reference).await.unwrap().expose_secret(),
            "second"
        );
        store.delete(&reference).await.unwrap();
        store.delete(&reference).await.unwrap();
        assert!(matches!(
            store.get(&reference).await.unwrap_err(),
            SecretError::NotFound(_)
        ));
    }

    #[tokio::test]
    async fn memory_store_follows_the_contract() {
        let store = MemorySecretStore::new();
        contract(&store).await;
        store.insert("arka/x", "hunter2");
        assert_eq!(store.len(), 1);
        assert!(!format!("{store:?}").contains("hunter2"));
    }

    /// Uses the real OS store: macOS may ask for permission interactively.
    #[tokio::test]
    #[ignore = "touches the real OS credential store (may prompt)"]
    async fn keychain_store_follows_the_contract() {
        contract(&OsSecretStore::with_service("Arka-tests")).await;
    }
}
