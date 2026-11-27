//! `SettingsRepository` over the key/value `settings` table.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::PathBuf;

use arka_application::background::ports::DockIcon;
use arka_application::ops::ports::{NotificationPrefs, VerificationSchedule};
use arka_application::ports::{RepoError, Settings, SettingsRepository};
use arka_domain::inventory::SecretRef;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::persistence::Database;
use crate::persistence::codec::{corrupt, db_err, from_json, parse_ts, to_json, ts};
use crate::persistence::tx::{read, write};

const REPOSITORY_ROOT: &str = "repository_root";
const STAGING_DIR: &str = "staging_dir";
const MAX_CONCURRENT_RUNS: &str = "max_concurrent_runs";
const MAX_RUNS_PER_SERVER: &str = "max_runs_per_server";
const DEFAULT_MIN_KEEP: &str = "default_min_keep";
// 2A-ops.
const SERVER_CONCURRENCY: &str = "server_concurrency";
const RUN_LOG_RETENTION_DAYS: &str = "run_log_retention_days";
const NOTIFICATIONS: &str = "notifications";
const WEBHOOK: &str = "webhook";
const VERIFICATION: &str = "verification";
// G-alerts: the global thresholds of the space watch (SDD §10.9).
const SPACE: &str = "space";
// G-tray: when the Dock shows Arka (SDD §14.15).
const DOCK_ICON: &str = "dock_icon";
const OPEN_WINDOW_AT_LOGIN: &str = "open_window_at_login";

/// `notifications` as stored.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[allow(clippy::struct_excessive_bools)]
struct NotificationsJson {
    run_failed: bool,
    restore_failed: bool,
    low_space: bool,
    host_key_changed: bool,
    verification_failed: bool,
    run_succeeded: bool,
}

impl From<NotificationPrefs> for NotificationsJson {
    fn from(p: NotificationPrefs) -> Self {
        Self {
            run_failed: p.run_failed,
            restore_failed: p.restore_failed,
            low_space: p.low_space,
            host_key_changed: p.host_key_changed,
            verification_failed: p.verification_failed,
            run_succeeded: p.run_succeeded,
        }
    }
}

impl From<NotificationsJson> for NotificationPrefs {
    fn from(p: NotificationsJson) -> Self {
        Self {
            run_failed: p.run_failed,
            restore_failed: p.restore_failed,
            low_space: p.low_space,
            host_key_changed: p.host_key_changed,
            verification_failed: p.verification_failed,
            run_succeeded: p.run_succeeded,
        }
    }
}

/// `webhook`: where the URL is in the keychain and how it is shown (never the URL itself).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct WebhookJson {
    secret: String,
    display: String,
}

/// `verification` as stored.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct VerificationJson {
    enabled: bool,
    every_days: u16,
    window_start_hour: u8,
    window_end_hour: u8,
}

/// SQLite implementation of [`SettingsRepository`]: one row per setting (`value_json`).
/// Missing keys take the defaults of [`Settings::with_root`] with the configured root.
#[derive(Debug, Clone)]
pub struct SqliteSettingsRepository {
    db: Database,
    default_root: PathBuf,
}

impl SqliteSettingsRepository {
    /// `default_root`: repository root used until the user picks one (`~/ArkaBackups`
    /// expanded).
    #[must_use]
    pub const fn new(db: Database, default_root: PathBuf) -> Self {
        Self { db, default_root }
    }
}

/// When the last complete pass of the periodic verification ended (RF-22). Not a setting
/// of the user: the verification service keeps it here.
const VERIFICATION_LAST_PASS: &str = "verification_last_pass_at";

impl SqliteSettingsRepository {
    /// The end of the last complete verification pass.
    pub async fn verification_last_pass(
        &self,
    ) -> Result<Option<chrono::DateTime<chrono::Utc>>, RepoError> {
        let raw: Option<String> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_scalar("SELECT value_json FROM settings WHERE key = ?")
                    .bind(VERIFICATION_LAST_PASS)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        raw.map(|r| from_json::<String>(&r).and_then(|t| parse_ts(&t)))
            .transpose()
    }

    pub async fn record_verification_pass(
        &self,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), RepoError> {
        let value = to_json(&ts(at))?;
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO settings (key, value_json) VALUES (?, ?)
                     ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
                )
                .bind(VERIFICATION_LAST_PASS)
                .bind(value)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}

fn path(raw: &str) -> Result<PathBuf, RepoError> {
    Ok(PathBuf::from(from_json::<String>(raw)?))
}

#[async_trait]
impl SettingsRepository for SqliteSettingsRepository {
    async fn get(&self) -> Result<Settings, RepoError> {
        let rows: HashMap<String, String> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as::<_, (String, String)>("SELECT key, value_json FROM settings")
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?
        .into_iter()
        .collect();
        let mut settings = Settings::with_root(self.default_root.clone());
        if let Some(raw) = rows.get(REPOSITORY_ROOT) {
            settings.repository_root = path(raw)?;
        }
        if let Some(raw) = rows.get(STAGING_DIR) {
            settings.staging_dir = from_json::<Option<String>>(raw)?.map(PathBuf::from);
        }
        if let Some(raw) = rows.get(MAX_CONCURRENT_RUNS) {
            settings.max_concurrent_runs = from_json(raw)?;
        }
        if let Some(raw) = rows.get(MAX_RUNS_PER_SERVER) {
            settings.max_runs_per_server = from_json(raw)?;
        }
        if let Some(raw) = rows.get(DEFAULT_MIN_KEEP) {
            settings.default_min_keep = NonZeroU32::new(from_json(raw)?)
                .ok_or_else(|| corrupt("default_min_keep must be > 0"))?;
        }
        if let Some(raw) = rows.get(SERVER_CONCURRENCY) {
            let map: std::collections::BTreeMap<String, u8> = from_json(raw)?;
            settings.server_concurrency = map
                .into_iter()
                .map(|(id, limit)| {
                    id.parse::<ServerId>()
                        .map(|id| (id, limit))
                        .map_err(|e| corrupt(format!("server_concurrency: {e}")))
                })
                .collect::<Result<_, _>>()?;
        }
        if let Some(raw) = rows.get(RUN_LOG_RETENTION_DAYS) {
            settings.run_log_retention_days = from_json(raw)?;
        }
        if let Some(raw) = rows.get(NOTIFICATIONS) {
            settings.notifications = from_json::<NotificationsJson>(raw)?.into();
        }
        if let Some(raw) = rows.get(WEBHOOK)
            && let Some(w) = from_json::<Option<WebhookJson>>(raw)?
        {
            settings.webhook =
                Some(SecretRef::new(&w.secret).map_err(|e| corrupt(format!("webhook: {e}")))?);
            settings.webhook_display = Some(w.display);
        }
        if let Some(raw) = rows.get(VERIFICATION) {
            let v: VerificationJson = from_json(raw)?;
            settings.verification = VerificationSchedule {
                enabled: v.enabled,
                every_days: v.every_days,
                window_start_hour: v.window_start_hour,
                window_end_hour: v.window_end_hour,
            };
        }
        if let Some(raw) = rows.get(SPACE) {
            settings.space = from_json::<crate::space::model::PolicyJson>(raw)?.into_domain()?;
        }
        if let Some(raw) = rows.get(DOCK_ICON) {
            // An unknown value (a newer Arka) keeps the default.
            settings.dock_icon = DockIcon::parse(&from_json::<String>(raw)?).unwrap_or_default();
        }
        if let Some(raw) = rows.get(OPEN_WINDOW_AT_LOGIN) {
            settings.open_window_at_login = from_json(raw)?;
        }
        Ok(settings)
    }

    async fn save(&self, settings: &Settings) -> Result<(), RepoError> {
        let utf8 = |p: &PathBuf| {
            p.to_str()
                .map(str::to_owned)
                .ok_or_else(|| RepoError::Backend(format!("{p:?} is not valid UTF-8")))
        };
        let pairs: Vec<(&'static str, String)> = vec![
            (REPOSITORY_ROOT, to_json(&utf8(&settings.repository_root)?)?),
            (
                STAGING_DIR,
                to_json(&settings.staging_dir.as_ref().map(utf8).transpose()?)?,
            ),
            (MAX_CONCURRENT_RUNS, to_json(&settings.max_concurrent_runs)?),
            (MAX_RUNS_PER_SERVER, to_json(&settings.max_runs_per_server)?),
            (DEFAULT_MIN_KEEP, to_json(&settings.default_min_keep.get())?),
            (
                SERVER_CONCURRENCY,
                to_json(
                    &settings
                        .server_concurrency
                        .iter()
                        .map(|(id, limit)| (id.to_string(), *limit))
                        .collect::<std::collections::BTreeMap<_, _>>(),
                )?,
            ),
            (
                RUN_LOG_RETENTION_DAYS,
                to_json(&settings.run_log_retention_days)?,
            ),
            (
                NOTIFICATIONS,
                to_json(&NotificationsJson::from(settings.notifications))?,
            ),
            (
                WEBHOOK,
                to_json(&settings.webhook.as_ref().map(|r| WebhookJson {
                    secret: r.as_str().to_owned(),
                    display: settings.webhook_display.clone().unwrap_or_default(),
                }))?,
            ),
            (
                VERIFICATION,
                to_json(&VerificationJson {
                    enabled: settings.verification.enabled,
                    every_days: settings.verification.every_days,
                    window_start_hour: settings.verification.window_start_hour,
                    window_end_hour: settings.verification.window_end_hour,
                })?,
            ),
            (
                SPACE,
                to_json(&crate::space::model::PolicyJson::from(settings.space))?,
            ),
            (DOCK_ICON, to_json(&settings.dock_icon.as_str())?),
            (
                OPEN_WINDOW_AT_LOGIN,
                to_json(&settings.open_window_at_login)?,
            ),
        ];
        write(&self.db, move |c| {
            Box::pin(async move {
                for (key, value) in pairs {
                    sqlx::query(
                        "INSERT INTO settings (key, value_json) VALUES (?, ?)
                         ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
                    )
                    .bind(key)
                    .bind(value)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                }
                Ok(())
            })
        })
        .await
    }
}
