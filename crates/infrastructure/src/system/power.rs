//! Anti-sleep (SDD §10.1): while at least one run holds a [`PowerAssertion`] the computer does
//! not go to sleep. Holders are reference counted: the system assertion is created by the
//! first holder and released when the last one is dropped.
//!
//! The `keepawake` crate covers both platforms: IOKit assertions on macOS
//! (`pmset -g assertions`) and `SetThreadExecutionState` on Windows (`powercfg /requests`).
//! The Windows call is **per thread**: the flags belong to the thread that set them and are
//! only cleared from that same thread. Runs start and end on arbitrary tokio workers, so the
//! assertion lives on a dedicated thread that creates it and drops it ([`KeepAwakeBackend`]).

use std::any::Any;
use std::sync::{Arc, Mutex, PoisonError};

use arka_application::ports::{PowerAssertion, PowerGuard};

/// Creates and releases the system-wide assertion (pluggable for tests).
pub trait AwakeBackend: Send + Sync {
    /// Starts preventing sleep. The returned value releases it when dropped.
    fn acquire(&self, reason: &str) -> Result<Box<dyn Any + Send>, String>;
}

/// The `keepawake` assertion (idle + system sleep), held by its own thread.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeepAwakeBackend;

/// Releases the assertion when dropped: it wakes the thread that holds it, which drops it
/// (on the thread that created it) and ends.
struct AwakeThread {
    release: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for AwakeThread {
    fn drop(&mut self) {
        drop(self.release.take());
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::warn!("the anti-sleep thread panicked");
        }
    }
}

impl AwakeBackend for KeepAwakeBackend {
    fn acquire(&self, reason: &str) -> Result<Box<dyn Any + Send>, String> {
        let reason = reason.to_owned();
        let (created_tx, created_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("arka-keepawake".to_owned())
            .spawn(move || {
                let awake = keepawake::Builder::default()
                    .idle(true)
                    .sleep(true)
                    .reason(reason)
                    .app_name("Arka")
                    .app_reverse_domain("app.arka.backup")
                    .create();
                match awake {
                    Ok(awake) => {
                        let _ = created_tx.send(Ok(()));
                        // Until the holder drops its sender.
                        let _ = release_rx.recv();
                        drop(awake);
                    }
                    Err(e) => {
                        let _ = created_tx.send(Err(e.to_string()));
                    }
                }
            })
            .map_err(|e| format!("anti-sleep thread: {e}"))?;
        let guard = AwakeThread {
            release: Some(release_tx),
            thread: Some(thread),
        };
        match created_rx.recv() {
            Ok(Ok(())) => Ok(Box::new(guard)),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("the anti-sleep thread ended early".to_owned()),
        }
    }
}

struct State {
    holders: usize,
    assertion: Option<Box<dyn Any + Send>>,
}

struct Shared {
    backend: Box<dyn AwakeBackend>,
    state: Mutex<State>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// [`PowerGuard`] of the host (macOS and Windows).
#[derive(Clone)]
pub struct HostPowerGuard {
    shared: Arc<Shared>,
}

/// The name the guard had while Arka only ran on macOS.
pub type MacPowerGuard = HostPowerGuard;

impl Default for HostPowerGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for HostPowerGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostPowerGuard")
            .field("holders", &self.holders())
            .finish()
    }
}

impl HostPowerGuard {
    /// With the `keepawake` backend.
    #[must_use]
    pub fn new() -> Self {
        Self::with_backend(KeepAwakeBackend)
    }

    #[must_use]
    pub fn with_backend(backend: impl AwakeBackend + 'static) -> Self {
        Self {
            shared: Arc::new(Shared {
                backend: Box::new(backend),
                state: Mutex::new(State {
                    holders: 0,
                    assertion: None,
                }),
            }),
        }
    }

    /// Number of live [`PowerAssertion`]s.
    #[must_use]
    pub fn holders(&self) -> usize {
        self.shared.lock().holders
    }

    /// Whether the system assertion is active.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.shared.lock().assertion.is_some()
    }
}

/// One holder; dropping it releases its reference.
struct Hold(Arc<Shared>);

impl Drop for Hold {
    fn drop(&mut self) {
        let released = {
            let mut state = self.0.lock();
            state.holders = state.holders.saturating_sub(1);
            if state.holders == 0 {
                state.assertion.take()
            } else {
                None
            }
        };
        if released.is_some() {
            tracing::debug!("power assertion released");
        }
        drop(released);
    }
}

impl PowerGuard for HostPowerGuard {
    fn hold(&self, reason: &str) -> PowerAssertion {
        let mut state = self.shared.lock();
        state.holders += 1;
        if state.assertion.is_none() {
            match self.shared.backend.acquire(reason) {
                Ok(assertion) => {
                    tracing::debug!(reason, "power assertion created");
                    state.assertion = Some(assertion);
                }
                // Not fatal: the backup runs anyway, the computer may sleep.
                Err(e) => tracing::warn!(error = %e, "could not prevent sleep"),
            }
        }
        drop(state);
        PowerAssertion::new(Hold(self.shared.clone()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[derive(Default, Clone)]
    struct Counting {
        created: Arc<AtomicUsize>,
        active: Arc<AtomicUsize>,
    }

    struct Token(Arc<AtomicUsize>);

    impl Drop for Token {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl AwakeBackend for Counting {
        fn acquire(&self, _reason: &str) -> Result<Box<dyn Any + Send>, String> {
            self.created.fetch_add(1, Ordering::SeqCst);
            self.active.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Token(self.active.clone())))
        }
    }

    #[test]
    fn one_system_assertion_for_many_runs() {
        let backend = Counting::default();
        let guard = HostPowerGuard::with_backend(backend.clone());
        let a = guard.hold("run a");
        let b = guard.hold("run b");
        assert_eq!(guard.holders(), 2);
        assert_eq!(backend.created.load(Ordering::SeqCst), 1);
        assert_eq!(backend.active.load(Ordering::SeqCst), 1);
        drop(a);
        assert!(guard.is_active(), "still one run");
        drop(b);
        assert!(!guard.is_active());
        assert_eq!(backend.active.load(Ordering::SeqCst), 0);
        let _c = guard.hold("run c");
        assert_eq!(backend.created.load(Ordering::SeqCst), 2);
    }

    struct Failing;

    impl AwakeBackend for Failing {
        fn acquire(&self, _reason: &str) -> Result<Box<dyn Any + Send>, String> {
            Err("denied".into())
        }
    }

    #[test]
    fn a_failing_backend_does_not_block_runs() {
        let guard = HostPowerGuard::with_backend(Failing);
        let held = guard.hold("run");
        assert_eq!(guard.holders(), 1);
        assert!(!guard.is_active());
        drop(held);
        assert_eq!(guard.holders(), 0);
    }

    /// The real assertion (it may fail without a session bus on Linux CI: not fatal).
    #[test]
    fn real_assertion_can_be_taken_and_released() {
        let guard = HostPowerGuard::new();
        let held = guard.hold("Arka test");
        drop(held);
        assert!(!guard.is_active());
    }

    /// The assertion is created and released on its own thread, whichever thread holds or
    /// drops the guard (Windows execution states belong to a thread).
    #[test]
    fn assertion_lives_on_one_thread() {
        let guard = HostPowerGuard::new();
        let held = std::thread::spawn({
            let guard = guard.clone();
            move || guard.hold("taken on one thread")
        })
        .join()
        .unwrap();
        std::thread::spawn(move || drop(held)).join().unwrap();
        assert_eq!(guard.holders(), 0);
        assert!(!guard.is_active());
    }
}
