//! What the handlers of the drills need, assembled by the composition root.

use std::sync::Arc;

use super::ports::{DrillReader, DrillRepository, DrillRunner, DrillStore};
use super::progress::DrillProgress;
use crate::ops::ports::ActivityRecorder;

/// The ports of the restore drills, besides the [`crate::AppContext`].
#[derive(Clone)]
pub struct DrillContext {
    pub store: Arc<dyn DrillStore>,
    pub repository: Arc<dyn DrillRepository>,
    pub reader: Arc<dyn DrillReader>,
    pub runner: Arc<dyn DrillRunner>,
    pub progress: Arc<DrillProgress>,
    /// Changes of the settings in the audit.
    pub activity: Arc<dyn ActivityRecorder>,
}
