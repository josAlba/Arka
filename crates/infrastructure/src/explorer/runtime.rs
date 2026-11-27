//! `ExplorerRuntime` on tokio: every preparation is a task that waits for the single slot of
//! the explorers (a semaphore of 1, separate from the backups'), so conversions never pile up
//! on the disk while copies run.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use arka_application::AppError;
use arka_application::explorer::ExplorerPipeline;
use arka_application::ports::ExplorerRuntime;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

/// Conversions at the same time.
pub const CONVERSION_SLOTS: usize = 1;

#[derive(Clone)]
pub struct TokioExplorerRuntime {
    pipeline: Arc<ExplorerPipeline>,
    slots: Arc<Semaphore>,
    tokens: Arc<Mutex<HashMap<String, CancellationToken>>>,
    /// Stops everything at shutdown.
    shutdown: CancellationToken,
}

impl std::fmt::Debug for TokioExplorerRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokioExplorerRuntime")
            .field("running", &self.active().len())
            .finish_non_exhaustive()
    }
}

impl TokioExplorerRuntime {
    #[must_use]
    pub fn new(pipeline: Arc<ExplorerPipeline>) -> Self {
        Self {
            pipeline,
            slots: Arc::new(Semaphore::new(CONVERSION_SLOTS)),
            tokens: Arc::default(),
            shutdown: CancellationToken::new(),
        }
    }

    /// Explorers queued or converting.
    #[must_use]
    pub fn active(&self) -> Vec<String> {
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }

    /// Cancels every conversion (shutdown).
    pub fn cancel_all(&self) {
        self.shutdown.cancel();
    }
}

impl ExplorerRuntime for TokioExplorerRuntime {
    fn submit(&self, explorer: &str) -> Result<(), AppError> {
        if self.shutdown.is_cancelled() {
            return Err(AppError::Unavailable("Arka is closing".into()));
        }
        let token = self.shutdown.child_token();
        {
            let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
            if tokens.contains_key(explorer) {
                return Ok(());
            }
            tokens.insert(explorer.to_owned(), token.clone());
        }
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|e| AppError::Internal(format!("no runtime: {e}")))?;
        let this = self.clone();
        let id = explorer.to_owned();
        handle.spawn(async move {
            let permit = tokio::select! {
                permit = this.slots.clone().acquire_owned() => permit.ok(),
                () = token.cancelled() => None,
            };
            this.pipeline.prepare(&id, token.clone()).await;
            drop(permit);
            this.tokens
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
        });
        Ok(())
    }

    fn cancel(&self, explorer: &str) -> bool {
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(explorer)
            .map(CancellationToken::cancel)
            .is_some()
    }
}
