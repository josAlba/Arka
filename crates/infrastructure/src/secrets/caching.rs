//! In-memory cache in front of a [`SecretStore`].
//!
//! Every read of the OS credential store may make macOS ask the user for the keychain
//! password, and Arka reads the same secrets again and again (health checks, monitors, space
//! checks, runs). This decorator reads each [`SecretRef`] from the inner store at most once
//! per process; `put` and `delete` keep the cache coherent.
//!
//! Errors are never cached as a final answer: a denied or failed read is remembered only for
//! a short backoff (so a "Deny" does not trigger a new prompt in a tight loop) and then
//! retried. "Not found" is not cached either (asking for an absent item never prompts).
//! Concurrent first reads of one reference hit the inner store once: each key has its own
//! async mutex held during the inner call.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_application::ports::{SecretError, SecretStore};
use arka_domain::inventory::SecretRef;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

/// How long a failed read is remembered before the OS store is asked again.
pub const DEFAULT_ERROR_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Slot {
    value: Option<SecretString>,
    /// Last failed read and when it happened.
    failure: Option<(Instant, String)>,
}

/// See the module documentation.
pub struct CachingSecretStore {
    inner: Arc<dyn SecretStore>,
    backoff: Duration,
    slots: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Slot>>>>,
}

impl std::fmt::Debug for CachingSecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachingSecretStore")
            .field("backoff", &self.backoff)
            .finish_non_exhaustive()
    }
}

impl CachingSecretStore {
    /// Wraps `inner` with the default error backoff.
    #[must_use]
    pub fn new(inner: Arc<dyn SecretStore>) -> Self {
        Self::with_backoff(inner, DEFAULT_ERROR_BACKOFF)
    }

    /// Wraps `inner`; failed reads are not retried before `backoff` has passed.
    #[must_use]
    pub fn with_backoff(inner: Arc<dyn SecretStore>, backoff: Duration) -> Self {
        Self {
            inner,
            backoff,
            slots: Mutex::new(HashMap::new()),
        }
    }

    fn slot(&self, reference: &SecretRef) -> Arc<tokio::sync::Mutex<Slot>> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(slots.entry(reference.as_str().to_owned()).or_default())
    }
}

fn copy(secret: &SecretString) -> SecretString {
    SecretString::from(secret.expose_secret().to_owned())
}

#[async_trait]
impl SecretStore for CachingSecretStore {
    async fn put(&self, reference: &SecretRef, secret: &SecretString) -> Result<(), SecretError> {
        let slot = self.slot(reference);
        let mut slot = slot.lock().await;
        slot.failure = None;
        match self.inner.put(reference, secret).await {
            Ok(()) => {
                slot.value = Some(copy(secret));
                Ok(())
            }
            Err(e) => {
                slot.value = None;
                Err(e)
            }
        }
    }

    async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError> {
        let slot = self.slot(reference);
        let mut slot = slot.lock().await;
        if let Some(value) = &slot.value {
            return Ok(copy(value));
        }
        if let Some((at, message)) = &slot.failure
            && at.elapsed() < self.backoff
        {
            return Err(SecretError::Unavailable(message.clone()));
        }
        match self.inner.get(reference).await {
            Ok(secret) => {
                slot.failure = None;
                let out = copy(&secret);
                slot.value = Some(secret);
                Ok(out)
            }
            Err(SecretError::Unavailable(message)) => {
                slot.failure = Some((Instant::now(), message.clone()));
                Err(SecretError::Unavailable(message))
            }
            Err(e) => Err(e),
        }
    }

    async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
        let slot = self.slot(reference);
        let mut slot = slot.lock().await;
        slot.value = None;
        slot.failure = None;
        self.inner.delete(reference).await
    }

    async fn exists(&self, reference: &SecretRef) -> Result<bool, SecretError> {
        let slot = self.slot(reference);
        let slot = slot.lock().await;
        if slot.value.is_some() {
            return Ok(true);
        }
        self.inner.exists(reference).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::secrets::MemorySecretStore;

    /// Counts the calls that reach the "OS" and can be told to fail reads.
    struct Counting {
        inner: MemorySecretStore,
        gets: AtomicUsize,
        fail: Mutex<bool>,
    }

    impl Counting {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                inner: MemorySecretStore::new(),
                gets: AtomicUsize::new(0),
                fail: Mutex::new(false),
            })
        }
        fn gets(&self) -> usize {
            self.gets.load(Ordering::SeqCst)
        }
        fn set_fail(&self, fail: bool) {
            *self.fail.lock().unwrap() = fail;
        }
    }

    #[async_trait]
    impl SecretStore for Counting {
        async fn put(&self, r: &SecretRef, s: &SecretString) -> Result<(), SecretError> {
            self.inner.put(r, s).await
        }
        async fn get(&self, r: &SecretRef) -> Result<SecretString, SecretError> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            if *self.fail.lock().unwrap() {
                return Err(SecretError::Unavailable("denied".into()));
            }
            self.inner.get(r).await
        }
        async fn delete(&self, r: &SecretRef) -> Result<(), SecretError> {
            self.inner.delete(r).await
        }
    }

    fn reference(name: &str) -> SecretRef {
        SecretRef::new(format!("arka/test/{name}")).unwrap()
    }

    #[tokio::test]
    async fn reads_hit_the_os_once() {
        let os = Counting::new();
        os.inner.insert("arka/test/a", "one");
        let cache = CachingSecretStore::new(os.clone());
        for _ in 0..5 {
            assert_eq!(
                cache.get(&reference("a")).await.unwrap().expose_secret(),
                "one"
            );
        }
        assert_eq!(os.gets(), 1);
    }

    #[tokio::test]
    async fn put_and_delete_keep_the_cache_coherent() {
        let os = Counting::new();
        let cache = CachingSecretStore::new(os.clone());
        let r = reference("b");
        cache.put(&r, &SecretString::from("v1")).await.unwrap();
        assert_eq!(cache.get(&r).await.unwrap().expose_secret(), "v1");
        assert_eq!(os.gets(), 0, "put fills the cache");
        cache.put(&r, &SecretString::from("v2")).await.unwrap();
        assert_eq!(cache.get(&r).await.unwrap().expose_secret(), "v2");
        cache.delete(&r).await.unwrap();
        assert!(matches!(cache.get(&r).await, Err(SecretError::NotFound(_))));
        assert_eq!(os.gets(), 1, "after a delete the OS is asked again");
    }

    #[tokio::test]
    async fn errors_are_retried_after_the_backoff_only() {
        let os = Counting::new();
        os.inner.insert("arka/test/c", "pw");
        os.set_fail(true);
        let cache = CachingSecretStore::with_backoff(os.clone(), Duration::from_millis(60));
        let r = reference("c");
        assert!(matches!(
            cache.get(&r).await,
            Err(SecretError::Unavailable(_))
        ));
        assert!(matches!(
            cache.get(&r).await,
            Err(SecretError::Unavailable(_))
        ));
        assert_eq!(os.gets(), 1, "no retry inside the backoff");
        os.set_fail(false);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(cache.get(&r).await.unwrap().expose_secret(), "pw");
        assert_eq!(os.gets(), 2, "the error was not cached for good");
    }

    #[tokio::test]
    async fn a_put_clears_a_pending_failure() {
        let os = Counting::new();
        os.set_fail(true);
        let cache = CachingSecretStore::new(os.clone());
        let r = reference("d");
        assert!(cache.get(&r).await.is_err());
        cache.put(&r, &SecretString::from("new")).await.unwrap();
        assert_eq!(cache.get(&r).await.unwrap().expose_secret(), "new");
    }

    #[tokio::test]
    async fn not_found_is_not_cached() {
        let os = Counting::new();
        let cache = CachingSecretStore::new(os.clone());
        let r = reference("e");
        assert!(matches!(cache.get(&r).await, Err(SecretError::NotFound(_))));
        os.inner.insert("arka/test/e", "late");
        assert_eq!(cache.get(&r).await.unwrap().expose_secret(), "late");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_first_reads_hit_the_os_once() {
        let os = Counting::new();
        os.inner.insert("arka/test/f", "pw");
        let cache = Arc::new(CachingSecretStore::new(os.clone()));
        let tasks: Vec<_> = (0..16)
            .map(|_| {
                let cache = Arc::clone(&cache);
                tokio::spawn(async move { cache.get(&reference("f")).await.unwrap() })
            })
            .collect();
        for t in tasks {
            assert_eq!(t.await.unwrap().expose_secret(), "pw");
        }
        assert_eq!(os.gets(), 1);
    }
}
