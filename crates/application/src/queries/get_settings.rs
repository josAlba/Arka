//! `GetSettings`: the Settings screen (with the free space of the repository).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::SettingsDto;
use crate::error::AppError;
use crate::ports::{DestinationStore, SettingsRepository};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetSettings;

impl Query for GetSettings {
    type Output = SettingsDto;
    const NAME: &'static str = "GetSettings";
}

pub struct GetSettingsHandler {
    settings: Arc<dyn SettingsRepository>,
    destination: Arc<dyn DestinationStore>,
}

impl GetSettingsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            settings: ctx.settings.clone(),
            destination: ctx.destination.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetSettings> for GetSettingsHandler {
    async fn handle(&self, _: GetSettings) -> Result<SettingsDto, AppError> {
        let s = self.settings.get().await?;
        let status = self.destination.status().await.ok();
        Ok(SettingsDto {
            repository_root: s.repository_root.to_string_lossy().into_owned(),
            staging_dir: s
                .staging_dir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            max_concurrent_runs: s.max_concurrent_runs,
            max_runs_per_server: s.max_runs_per_server,
            default_min_keep: s.default_min_keep.get(),
            repository_mounted: status.as_ref().is_some_and(|st| st.mounted),
            repository_free_bytes: status.filter(|st| st.mounted).map(|st| st.free.bytes()),
            server_concurrency: s
                .server_concurrency
                .iter()
                .map(|(id, limit)| (id.to_string(), *limit))
                .collect(),
            run_log_retention_days: s.run_log_retention_days,
            notifications: crate::ops::dto::NotificationSettingsDto::new(
                s.notifications,
                s.webhook_display.clone(),
            ),
            verification: s.verification.into(),
            space: s.space.into(),
            dock_icon: s.dock_icon,
            open_window_at_login: s.open_window_at_login,
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::TestEnv;

    #[test]
    fn returns_settings_and_space() {
        let env = TestEnv::new();
        let dto = block_on(env.queries().ask(GetSettings)).unwrap();
        assert_eq!(dto.repository_root, "/Users/test/ArkaBackups");
        assert_eq!(dto.max_concurrent_runs, 4);
        assert!(dto.repository_mounted);
        assert!(dto.repository_free_bytes.is_some());
        env.store.unmount();
        let dto = block_on(env.queries().ask(GetSettings)).unwrap();
        assert!(!dto.repository_mounted);
        assert_eq!(dto.repository_free_bytes, None);
    }
}
