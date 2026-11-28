//! `GetUiPreferences(key)`: the stored JSON of an interface preference (`None`: never saved).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::ui_prefs::ports::UiPreferencesStore;
use crate::ui_prefs::{UiPrefsContext, validate_key};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetUiPreferences {
    pub key: String,
}

impl Query for GetUiPreferences {
    type Output = Option<String>;
    const NAME: &'static str = "GetUiPreferences";

    fn validate(&self) -> Result<(), AppError> {
        Ok(validate_key(&self.key)?)
    }
}

pub struct GetUiPreferencesHandler {
    store: Arc<dyn UiPreferencesStore>,
}

impl GetUiPreferencesHandler {
    #[must_use]
    pub fn new(prefs: &UiPrefsContext) -> Self {
        Self {
            store: prefs.store.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetUiPreferences> for GetUiPreferencesHandler {
    async fn handle(&self, query: GetUiPreferences) -> Result<Option<String>, AppError> {
        Ok(self.store.get(&query.key).await?)
    }
}
