//! `UpdateSettings`: repository root, staging, concurrency (global, per server and the
//! overrides of some servers), default `min_keep`, days of the run logs, notifications and
//! the schedule of the verification.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::{AppError, ConflictKind};
use crate::ops::ports::VerificationSchedule;
use crate::ports::{RunRepository, ServerRepository, Settings, SettingsRepository};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UpdateSettings {
    /// Absolute path. Refused while runs are active. Existing versions are not moved
    /// (`ChangeRepositoryRoot` with guided migration is phase 2).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub repository_root: Option<String>,
    /// Absolute path; an empty string restores the default staging folder.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub staging_dir: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub max_concurrent_runs: Option<u8>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub max_runs_per_server: Option<u8>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub default_min_keep: Option<u32>,
    /// Every concurrency override (`serverId → limit`); replaces the stored ones. Servers
    /// that do not exist are refused; a limit equal to `max_runs_per_server` is dropped.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub server_concurrency: Option<crate::ops::dto::ServerConcurrencyMap>,
    /// 1..=3650 days.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub run_log_retention_days: Option<u16>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub notifications: Option<crate::ops::dto::NotificationPrefsInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub verification: Option<crate::ops::dto::VerificationScheduleDto>,
    /// The global thresholds of the space watch (SDD §10.9).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub space: Option<crate::space::dto::LowSpacePolicyDto>,
    /// When the Dock shows Arka (macOS, SDD §14.15).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub dock_icon: Option<crate::background::ports::DockIcon>,
    /// Started with the session: also open the window.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub open_window_at_login: Option<bool>,
}

fn invalid(field: &'static str, reason: &str) -> AppError {
    DomainError::InvalidValue {
        field,
        reason: reason.to_owned(),
    }
    .into()
}

fn absolute(field: &'static str, raw: &str) -> Result<PathBuf, AppError> {
    let path = PathBuf::from(raw.trim());
    if path.is_absolute() && !raw.chars().any(char::is_control) {
        Ok(path)
    } else {
        Err(invalid(field, "must be an absolute path"))
    }
}

fn concurrency(field: &'static str, value: u8) -> Result<u8, AppError> {
    if (1..=Settings::MAX_CONCURRENCY).contains(&value) {
        Ok(value)
    } else {
        Err(invalid(field, "must be between 1 and 16"))
    }
}

impl UpdateSettings {
    /// Applies the changes to `current`.
    fn apply(&self, current: &Settings) -> Result<Settings, AppError> {
        let mut next = current.clone();
        if let Some(root) = &self.repository_root {
            next.repository_root = absolute("repository_root", root)?;
        }
        if let Some(staging) = &self.staging_dir {
            next.staging_dir = if staging.trim().is_empty() {
                None
            } else {
                Some(absolute("staging_dir", staging)?)
            };
        }
        if let Some(n) = self.max_concurrent_runs {
            next.max_concurrent_runs = concurrency("max_concurrent_runs", n)?;
        }
        if let Some(n) = self.max_runs_per_server {
            next.max_runs_per_server = concurrency("max_runs_per_server", n)?;
        }
        if next.max_runs_per_server > next.max_concurrent_runs {
            return Err(invalid(
                "max_runs_per_server",
                "cannot exceed max_concurrent_runs",
            ));
        }
        if let Some(n) = self.default_min_keep {
            next.default_min_keep =
                NonZeroU32::new(n).ok_or_else(|| invalid("default_min_keep", "must be > 0"))?;
        }
        if let Some(overrides) = &self.server_concurrency {
            let mut parsed = BTreeMap::new();
            for (id, limit) in overrides {
                let id: ServerId = crate::support::parse_id(id)?;
                parsed.insert(id, concurrency("server_concurrency", *limit)?);
            }
            next.server_concurrency = parsed;
        }
        // An override equal to the default is no override.
        let default = next.max_runs_per_server;
        next.server_concurrency.retain(|_, limit| *limit != default);
        if next
            .server_concurrency
            .values()
            .any(|limit| *limit > next.max_concurrent_runs)
        {
            return Err(invalid(
                "server_concurrency",
                "cannot exceed max_concurrent_runs",
            ));
        }
        if let Some(days) = self.run_log_retention_days {
            if !(1..=Settings::MAX_RUN_LOG_RETENTION_DAYS).contains(&days) {
                return Err(invalid(
                    "run_log_retention_days",
                    "must be between 1 and 3650",
                ));
            }
            next.run_log_retention_days = days;
        }
        if let Some(prefs) = self.notifications.clone() {
            next.notifications = prefs.into();
        }
        if let Some(schedule) = self.verification.clone() {
            if !(1..=VerificationSchedule::MAX_EVERY_DAYS).contains(&schedule.every_days) {
                return Err(invalid(
                    "verification",
                    "every_days must be between 1 and 90",
                ));
            }
            if schedule.window_start_hour > 23 || schedule.window_end_hour > 23 {
                return Err(invalid("verification", "hours must be between 0 and 23"));
            }
            next.verification = schedule.into();
        }
        if let Some(space) = &self.space {
            next.space = arka_domain::ops::LowSpacePolicy::try_from(space)?;
        }
        if let Some(dock) = self.dock_icon {
            next.dock_icon = dock;
        }
        if let Some(open) = self.open_window_at_login {
            next.open_window_at_login = open;
        }
        Ok(next)
    }
}

impl Command for UpdateSettings {
    type Output = ();
    const NAME: &'static str = "UpdateSettings";

    fn validate(&self) -> Result<(), AppError> {
        // Field by field; the cross-field rule needs the stored settings (handler).
        let mut base = Settings::with_root(PathBuf::from("/"));
        base.max_concurrent_runs = Settings::MAX_CONCURRENCY;
        self.apply(&base).map(drop)
    }
}

pub struct UpdateSettingsHandler {
    settings: Arc<dyn SettingsRepository>,
    runs: Arc<dyn RunRepository>,
    servers: Arc<dyn ServerRepository>,
}

impl UpdateSettingsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            settings: ctx.settings.clone(),
            runs: ctx.runs.clone(),
            servers: ctx.servers.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<UpdateSettings> for UpdateSettingsHandler {
    async fn handle(&self, cmd: UpdateSettings) -> Result<(), AppError> {
        let current = self.settings.get().await?;
        let next = cmd.apply(&current)?;
        if cmd.server_concurrency.is_some() {
            for server in next.server_concurrency.keys() {
                if self.servers.get(*server).await?.is_none() {
                    return Err(AppError::not_found("server", server));
                }
            }
        }
        let moves_storage = next.repository_root != current.repository_root
            || next.staging_dir != current.staging_dir;
        if moves_storage && !self.runs.list_active().await?.is_empty() {
            return Err(AppError::Conflict(ConflictKind::RunsActive));
        }
        if next != current {
            self.settings.save(&next).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::RunPlanNow;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn updates_and_validates() {
        let env = TestEnv::new();
        // An absolute path of this system (`/Volumes/…` is not one on Windows).
        let root = std::env::temp_dir().join("Backup SSD").join("Arka");
        let cmd = UpdateSettings {
            repository_root: Some(root.to_string_lossy().into_owned()),
            max_concurrent_runs: Some(6),
            max_runs_per_server: Some(2),
            default_min_keep: Some(3),
            ..Default::default()
        };
        block_on(env.commands().dispatch(cmd)).unwrap();
        let s = env.settings.current();
        assert_eq!(s.repository_root, root);
        assert_eq!(s.max_concurrent_runs, 6);
        assert_eq!(s.default_min_keep.get(), 3);
        assert_eq!(
            s.dock_icon,
            crate::background::ports::DockIcon::WhileWindowOpen
        );
        block_on(env.commands().dispatch(UpdateSettings {
            dock_icon: Some(crate::background::ports::DockIcon::Always),
            open_window_at_login: Some(true),
            ..Default::default()
        }))
        .unwrap();
        assert_eq!(
            env.settings.current().dock_icon,
            crate::background::ports::DockIcon::Always
        );
        assert!(env.settings.current().open_window_at_login);
        assert_eq!(
            s.repository_root,
            env.settings.current().repository_root,
            "the rest stays"
        );
        for bad in [
            UpdateSettings {
                repository_root: Some("relative/path".into()),
                ..Default::default()
            },
            UpdateSettings {
                max_concurrent_runs: Some(0),
                ..Default::default()
            },
            UpdateSettings {
                max_runs_per_server: Some(9),
                ..Default::default()
            },
        ] {
            let err = block_on(env.commands().dispatch(bad)).unwrap_err();
            assert_eq!(err.code(), "validation");
        }
    }

    #[test]
    fn overrides_log_days_notifications_and_verification() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let other = env.seed_server("web-02", vec![mysql_access()]);
        let cmd = UpdateSettings {
            max_concurrent_runs: Some(4),
            server_concurrency: Some(BTreeMap::from([
                (server.id().to_string(), 3),
                (other.id().to_string(), 1),
            ])),
            run_log_retention_days: Some(30),
            notifications: Some(crate::ops::dto::NotificationPrefsInput {
                run_failed: true,
                restore_failed: false,
                low_space: true,
                host_key_changed: true,
                verification_failed: true,
                run_succeeded: true,
            }),
            verification: Some(crate::ops::dto::VerificationScheduleDto {
                enabled: true,
                every_days: 14,
                window_start_hour: 22,
                window_end_hour: 5,
            }),
            ..Default::default()
        };
        block_on(env.commands().dispatch(cmd)).unwrap();
        let s = env.settings.current();
        assert_eq!(
            s.server_concurrency,
            BTreeMap::from([(server.id(), 3)]),
            "an override equal to the default (1) is dropped"
        );
        assert_eq!(s.server_limit(server.id()), 3);
        assert_eq!(s.server_limit(other.id()), 1);
        assert_eq!(s.run_log_retention_days, 30);
        assert!(s.notifications.run_succeeded && !s.notifications.restore_failed);
        assert_eq!(s.verification.every_days, 14);
        let dto = block_on(env.queries().ask(crate::queries::GetSettings)).unwrap();
        assert_eq!(
            dto.server_concurrency.get(&server.id().to_string()),
            Some(&3)
        );
        assert_eq!(dto.run_log_retention_days, 30);
        assert!(dto.notifications.run_succeeded);
        assert_eq!(dto.notifications.webhook, None);
        assert_eq!(dto.verification.window_start_hour, 22);
        for bad in [
            UpdateSettings {
                server_concurrency: Some(BTreeMap::from([(server.id().to_string(), 9)])),
                ..Default::default()
            },
            UpdateSettings {
                server_concurrency: Some(BTreeMap::from([("nope".to_owned(), 2)])),
                ..Default::default()
            },
            UpdateSettings {
                run_log_retention_days: Some(0),
                ..Default::default()
            },
            UpdateSettings {
                verification: Some(crate::ops::dto::VerificationScheduleDto {
                    enabled: true,
                    every_days: 0,
                    window_start_hour: 1,
                    window_end_hour: 6,
                }),
                ..Default::default()
            },
        ] {
            assert!(block_on(env.commands().dispatch(bad)).is_err());
        }
        let unknown = arka_domain::shared::ServerId::new().to_string();
        let err = block_on(env.commands().dispatch(UpdateSettings {
            server_concurrency: Some(BTreeMap::from([(unknown, 2)])),
            ..Default::default()
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    #[test]
    fn root_cannot_move_while_runs_are_active() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap();
        let err = block_on(
            env.commands().dispatch(UpdateSettings {
                repository_root: Some(
                    std::env::temp_dir()
                        .join("elsewhere")
                        .to_string_lossy()
                        .into_owned(),
                ),
                ..Default::default()
            }),
        )
        .unwrap_err();
        assert_eq!(err, AppError::Conflict(ConflictKind::RunsActive));
        // Concurrency can still change.
        block_on(env.commands().dispatch(UpdateSettings {
            max_concurrent_runs: Some(2),
            ..Default::default()
        }))
        .unwrap();
    }
}
