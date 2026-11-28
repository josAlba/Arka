//! What the daily operations need, assembled by the composition root.

use std::sync::Arc;

use super::hooks::HookRunner;
use super::ports::{
    DailyReader, DailyStore, DeferredRuns, EmailSender, PowerConditions, SshConfigSource,
};
use crate::background::ports::SchedulePauseStore;
use crate::ops::ports::{ActivityRecorder, Notifier, WebhookClient};

/// The ports of the daily operations (SDD §10.12–§10.14), besides the [`crate::AppContext`].
#[derive(Clone)]
pub struct DailyContext {
    pub store: Arc<dyn DailyStore>,
    pub power: Arc<dyn PowerConditions>,
    /// Shared with the scheduler.
    pub deferred: Arc<DeferredRuns>,
    pub email: Arc<dyn EmailSender>,
    pub reader: Arc<dyn DailyReader>,
    pub ssh_config: Arc<dyn SshConfigSource>,
    pub hooks: HookRunner,
    /// The pause band of the calendar.
    pub pause: Arc<dyn SchedulePauseStore>,
    /// The report as a system notification and by the webhook.
    pub notifier: Arc<dyn Notifier>,
    pub webhook: Arc<dyn WebhookClient>,
    /// Changes of the settings in the audit.
    pub activity: Arc<dyn ActivityRecorder>,
}
