//! Fakes of the small system ports.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_domain::inventory::SecretRef;
use arka_domain::shared::RunId;
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use secrecy::{ExposeSecret, SecretString};
use tokio_util::sync::CancellationToken;

use super::lock;
use crate::dto::MacModel;
use crate::error::AppError;
use crate::ports::{
    Clock, PowerAssertion, PowerGuard, RunExecutor, RunLogLine, RunLogReader, SecretError,
    SecretStore, Sleeper, StoreError, SystemInfo,
};

/// A clock that only moves when told (default: 2026-11-26 03:15:00 UTC).
pub struct FixedClock {
    now: Mutex<DateTime<Utc>>,
}

impl Default for FixedClock {
    fn default() -> Self {
        Self::at(
            Utc.with_ymd_and_hms(2026, 11, 26, 3, 15, 0)
                .single()
                .unwrap_or_default(),
        )
    }
}

impl FixedClock {
    #[must_use]
    pub fn at(now: DateTime<Utc>) -> Self {
        Self {
            now: Mutex::new(now),
        }
    }

    /// Same as [`Clock::now`], without importing the trait.
    #[must_use]
    pub fn now(&self) -> DateTime<Utc> {
        *lock(&self.now)
    }

    pub fn set(&self, now: DateTime<Utc>) {
        *lock(&self.now) = now;
    }

    pub fn advance(&self, by: TimeDelta) {
        *lock(&self.now) += by;
    }
}

impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        *lock(&self.now)
    }
}

/// "Mac mini de prueba".
pub struct FakeSystemInfo;

impl SystemInfo for FakeSystemInfo {
    fn host_name(&self) -> String {
        "Mac mini de prueba".to_owned()
    }

    fn model(&self) -> MacModel {
        MacModel::MacMini
    }
}

/// Counts active power assertions.
#[derive(Default)]
pub struct FakePowerGuard {
    active: Arc<AtomicUsize>,
    holds: AtomicUsize,
}

struct Held(Arc<AtomicUsize>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl FakePowerGuard {
    #[must_use]
    pub fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn holds(&self) -> usize {
        self.holds.load(Ordering::SeqCst)
    }
}

impl PowerGuard for FakePowerGuard {
    fn hold(&self, _reason: &str) -> PowerAssertion {
        self.active.fetch_add(1, Ordering::SeqCst);
        self.holds.fetch_add(1, Ordering::SeqCst);
        PowerAssertion::new(Held(self.active.clone()))
    }
}

/// Returns at once and records the requested delays. Can cancel a token when called.
#[derive(Default)]
pub struct InstantSleeper {
    slept: Mutex<Vec<Duration>>,
    cancel: Mutex<Option<CancellationToken>>,
}

impl InstantSleeper {
    #[must_use]
    pub fn slept(&self) -> Vec<Duration> {
        lock(&self.slept).clone()
    }

    /// Cancels `token` during the next back-off.
    pub fn cancel_while_sleeping(&self, token: CancellationToken) {
        *lock(&self.cancel) = Some(token);
    }
}

#[async_trait]
impl Sleeper for InstantSleeper {
    async fn sleep(&self, duration: Duration) {
        lock(&self.slept).push(duration);
        let token = lock(&self.cancel).take();
        if let Some(token) = token {
            token.cancel();
            // Never wake up: the pipeline must react to the cancellation.
            futures::future::pending::<()>().await;
        }
    }
}

/// An in-memory keychain.
#[derive(Default)]
pub struct MemorySecretStore {
    secrets: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    pub fn insert(&self, reference: &str, secret: &str) {
        lock(&self.secrets).insert(reference.to_owned(), secret.to_owned());
    }

    #[must_use]
    pub fn len(&self) -> usize {
        lock(&self.secrets).len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub fn get_sync(&self, reference: &str) -> Option<String> {
        lock(&self.secrets).get(reference).cloned()
    }
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn put(&self, reference: &SecretRef, secret: &SecretString) -> Result<(), SecretError> {
        self.insert(reference.as_str(), secret.expose_secret());
        Ok(())
    }

    async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError> {
        self.get_sync(reference.as_str())
            .map(SecretString::from)
            .ok_or_else(|| SecretError::NotFound(reference.to_string()))
    }

    async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError> {
        lock(&self.secrets).remove(reference.as_str());
        Ok(())
    }
}

/// Records submissions and cancellations (it never executes anything).
#[derive(Default)]
pub struct RecordingExecutor {
    submitted: Mutex<Vec<RunId>>,
    cancelled: Mutex<Vec<RunId>>,
    known: Mutex<HashSet<RunId>>,
    reject: Mutex<bool>,
}

impl RecordingExecutor {
    #[must_use]
    pub fn submitted(&self) -> Vec<RunId> {
        lock(&self.submitted).clone()
    }

    #[must_use]
    pub fn cancelled(&self) -> Vec<RunId> {
        lock(&self.cancelled).clone()
    }

    /// Forgets every run (as after a restart).
    pub fn forget_all(&self) {
        lock(&self.known).clear();
    }

    pub fn reject_submissions(&self) {
        *lock(&self.reject) = true;
    }
}

impl RunExecutor for RecordingExecutor {
    fn submit(&self, run: RunId) -> Result<(), AppError> {
        if *lock(&self.reject) {
            return Err(AppError::Unavailable("executor stopped".into()));
        }
        lock(&self.submitted).push(run);
        lock(&self.known).insert(run);
        Ok(())
    }

    fn cancel(&self, run: RunId) -> bool {
        if lock(&self.known).contains(&run) {
            lock(&self.cancelled).push(run);
            true
        } else {
            false
        }
    }
}

/// Run logs in memory.
#[derive(Default)]
pub struct MemoryRunLogs {
    logs: Mutex<HashMap<RunId, Vec<RunLogLine>>>,
}

impl MemoryRunLogs {
    pub fn push(&self, run: RunId, line: RunLogLine) {
        lock(&self.logs).entry(run).or_default().push(line);
    }
}

#[async_trait]
impl RunLogReader for MemoryRunLogs {
    fn location(&self, run: RunId) -> String {
        format!("/Users/test/Library/Logs/Arka/runs/{run}.log")
    }

    async fn read(&self, run: RunId) -> Result<Vec<RunLogLine>, StoreError> {
        Ok(lock(&self.logs).get(&run).cloned().unwrap_or_default())
    }
}
