//! Ports of Arka in the background (SDD §14.15): the pause of the scheduled copies.

use arka_time::Timestamp;
use async_trait::async_trait;

use crate::ports::RepoError;

/// When the Dock shows Arka (macOS, SDD §14.15 "Mostrar Arka en el Dock"). Windows ignores
/// it: the taskbar button follows the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum DockIcon {
    /// Only while the window is open (the default): with the window closed Arka is only in
    /// the menu bar, and not in ⌘⇥ either.
    #[default]
    WhileWindowOpen,
    /// Always, like any other app.
    Always,
}

impl DockIcon {
    /// The stored name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WhileWindowOpen => "while_window_open",
            Self::Always => "always",
        }
    }

    /// From the stored name (`None` if unknown).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "while_window_open" => Some(Self::WhileWindowOpen),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

/// The scheduled copies are paused: the scheduler launches none until `until` (or until
/// `ResumeSchedule` when `until` is `None`). "Copiar ahora" and the copies in progress are
/// not affected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulePause {
    /// When the pause started.
    pub since: Timestamp,
    /// When it ends by itself (`None`: until the user resumes).
    pub until: Option<Timestamp>,
}

impl SchedulePause {
    /// The pause still holds at `now`.
    #[must_use]
    pub fn is_active(&self, now: Timestamp) -> bool {
        self.until.is_none_or(|until| now < until)
    }
}

/// Where the pause is kept (it survives a restart). The implementation is shared by the
/// commands and the scheduler, which asks it on every tick: reads must be cheap (cached).
#[async_trait]
pub trait SchedulePauseStore: Send + Sync {
    /// The current pause, expired or not.
    async fn get(&self) -> Result<Option<SchedulePause>, RepoError>;
    /// Replaces the pause (`None`: resumed).
    async fn set(&self, pause: Option<SchedulePause>) -> Result<(), RepoError>;
    /// Clears the pause if it expired at `now` and answers it (atomic with respect to
    /// [`Self::set`]: a pause set meanwhile is never cleared).
    async fn expire(&self, now: Timestamp) -> Result<Option<SchedulePause>, RepoError>;
}

/// What Arka remembers about its own updates (SDD §16.3).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdatePreferences {
    /// "Instalar siempre automáticamente".
    pub automatic: bool,
    /// The last check that got an answer.
    pub last_checked_at: Option<Timestamp>,
    /// The version the system notification already announced (once per version).
    pub notified: Option<String>,
    /// The version being installed when Arka closed: the next start tells whether it worked.
    pub installing: Option<String>,
    /// A version whose installation failed or was cancelled: never installed automatically
    /// again (by hand it still can be, and a newer one is installed as usual).
    pub skipped: Option<String>,
}

/// Where the [`UpdatePreferences`] are kept.
#[async_trait]
pub trait UpdatePreferencesStore: Send + Sync {
    async fn update_preferences(&self) -> Result<UpdatePreferences, RepoError>;
    async fn set_update_preferences(&self, prefs: &UpdatePreferences) -> Result<(), RepoError>;
}

/// In-memory [`SchedulePauseStore`] (tests and headless runs).
#[derive(Debug, Default)]
pub struct MemorySchedulePauseStore {
    pause: std::sync::Mutex<Option<SchedulePause>>,
}

impl MemorySchedulePauseStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<SchedulePause>> {
        self.pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The pause, synchronously (tests).
    #[must_use]
    pub fn current(&self) -> Option<SchedulePause> {
        *self.lock()
    }
}

#[async_trait]
impl SchedulePauseStore for MemorySchedulePauseStore {
    async fn get(&self) -> Result<Option<SchedulePause>, RepoError> {
        Ok(*self.lock())
    }

    async fn set(&self, pause: Option<SchedulePause>) -> Result<(), RepoError> {
        *self.lock() = pause;
        Ok(())
    }

    async fn expire(&self, now: Timestamp) -> Result<Option<SchedulePause>, RepoError> {
        let mut guard = self.lock();
        match *guard {
            Some(pause) if !pause.is_active(now) => {
                *guard = None;
                Ok(Some(pause))
            }
            _ => Ok(None),
        }
    }
}
