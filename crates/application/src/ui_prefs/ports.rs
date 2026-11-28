//! Port of the interface preferences (SDD §14.3, §13 `ui_prefs`).

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::ports::RepoError;

/// Where the interface preferences are kept: one JSON object per key.
#[async_trait]
pub trait UiPreferencesStore: Send + Sync {
    /// The stored JSON of `key`, if any.
    async fn get(&self, key: &str) -> Result<Option<String>, RepoError>;
    /// Replaces the JSON of `key` (`None`: forgets it). The store rejects a value that is not
    /// valid JSON.
    async fn put(
        &self,
        key: &str,
        value: Option<String>,
        at: DateTime<Utc>,
    ) -> Result<(), RepoError>;
}

/// In-memory [`UiPreferencesStore`] (tests and headless runs). It does not parse the JSON.
#[derive(Debug, Default)]
pub struct MemoryUiPreferencesStore {
    values: std::sync::Mutex<HashMap<String, String>>,
}

impl MemoryUiPreferencesStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The stored value, synchronously (tests).
    #[must_use]
    pub fn value(&self, key: &str) -> Option<String> {
        self.lock().get(key).cloned()
    }
}

#[async_trait]
impl UiPreferencesStore for MemoryUiPreferencesStore {
    async fn get(&self, key: &str) -> Result<Option<String>, RepoError> {
        Ok(self.lock().get(key).cloned())
    }

    async fn put(
        &self,
        key: &str,
        value: Option<String>,
        _at: DateTime<Utc>,
    ) -> Result<(), RepoError> {
        let mut values = self.lock();
        match value {
            Some(value) => values.insert(key.to_owned(), value),
            None => values.remove(key),
        };
        Ok(())
    }
}
