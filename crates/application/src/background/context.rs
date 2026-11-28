//! What the background handlers need, assembled by the composition root.

use std::sync::Arc;

use super::ports::SchedulePauseStore;
use crate::ops::alerts::ports::AlertReader;
use crate::ops::ports::ActivityRecorder;

/// The ports of Arka in the background (SDD §14.15), besides the [`crate::AppContext`].
#[derive(Clone)]
pub struct BackgroundContext {
    /// The pause of the scheduled copies (shared with the scheduler).
    pub pause: Arc<dyn SchedulePauseStore>,
    /// `rm_alerts`: the counts and the newest open alerts of the quick panel.
    pub alerts: Arc<dyn AlertReader>,
    /// "Copias en pausa" and "Copias reanudadas" in the activity log.
    pub activity: Arc<dyn ActivityRecorder>,
}
