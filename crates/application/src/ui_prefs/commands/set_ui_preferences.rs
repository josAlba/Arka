//! `SetUiPreferences(key, value?)`: replaces (or, with `None`, forgets) an interface
//! preference. The UI coalesces its writes (one every 500 ms at most while the user drags).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::Clock;
use crate::ui_prefs::ports::UiPreferencesStore;
use crate::ui_prefs::{UiPrefsContext, validate_key, validate_value};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetUiPreferences {
    /// `schematic.layout.convergent`…
    pub key: String,
    /// A JSON object; absent: forget the preference.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub value: Option<String>,
}

impl Command for SetUiPreferences {
    type Output = ();
    const NAME: &'static str = "SetUiPreferences";
    // A preference is not domain state: no events, nothing to undo with other writes.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        validate_key(&self.key)?;
        if let Some(value) = &self.value {
            validate_value(value)?;
        }
        Ok(())
    }
}

pub struct SetUiPreferencesHandler {
    store: Arc<dyn UiPreferencesStore>,
    clock: Arc<dyn Clock>,
}

impl SetUiPreferencesHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, prefs: &UiPrefsContext) -> Self {
        Self {
            store: prefs.store.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetUiPreferences> for SetUiPreferencesHandler {
    async fn handle(&self, cmd: SetUiPreferences) -> Result<(), AppError> {
        self.store
            .put(&cmd.key, cmd.value, self.clock.now())
            .await?;
        Ok(())
    }
}
