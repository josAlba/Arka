//! [`DailyStore`] over the key/value `settings` table: `daily_ops` (the settings of this
//! package, JSON) and `daily_report_sent_at`. Not a migration: the table exists.

use arka_application::daily::ports::{
    DailySettings, DailyStore, EmailSecurity, EmailServer, ReportFrequency, ReportSchedule,
};
use arka_application::ops::ports::NotificationPrefs;
use arka_application::ports::RepoError;
use arka_domain::inventory::SecretRef;
use arka_domain::tasks::RunConditions;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::persistence::Database;
use crate::persistence::codec::{db_err, from_json, parse_ts, to_json, ts};
use crate::persistence::tx::{read, write};

const SETTINGS: &str = "daily_ops";
const REPORT_SENT_AT: &str = "daily_report_sent_at";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConditionsJson {
    ac_power_only: bool,
    avoid_metered: bool,
    #[serde(default)]
    ssids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
struct ReportJson {
    enabled: bool,
    frequency: String,
    weekday: u8,
    day_of_month: u8,
    hour: u8,
    minute: u8,
    notify: bool,
    email: bool,
    webhook: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EmailJson {
    host: String,
    port: u16,
    security: String,
    user: Option<String>,
    /// The keychain reference (never the password).
    password_ref: Option<String>,
    from: String,
    to: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
struct PrefsJson {
    run_failed: bool,
    restore_failed: bool,
    low_space: bool,
    host_key_changed: bool,
    verification_failed: bool,
    run_succeeded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DailyJson {
    conditions: ConditionsJson,
    wake_for_copies: bool,
    report: ReportJson,
    email: Option<EmailJson>,
    email_alerts: PrefsJson,
}

fn encode(s: &DailySettings) -> DailyJson {
    let p = &s.email_alerts;
    DailyJson {
        conditions: ConditionsJson {
            ac_power_only: s.conditions.ac_power_only(),
            avoid_metered: s.conditions.avoid_metered(),
            ssids: s.conditions.ssids().to_vec(),
        },
        wake_for_copies: s.wake_for_copies,
        report: ReportJson {
            enabled: s.report.enabled,
            frequency: s.report.frequency.as_str().to_owned(),
            weekday: s.report.weekday,
            day_of_month: s.report.day_of_month,
            hour: s.report.hour,
            minute: s.report.minute,
            notify: s.report.notify,
            email: s.report.email,
            webhook: s.report.webhook,
        },
        email: s.email.as_ref().map(|e| EmailJson {
            host: e.host.clone(),
            port: e.port,
            security: e.security.as_str().to_owned(),
            user: e.user.clone(),
            password_ref: e.password.as_ref().map(|r| r.as_str().to_owned()),
            from: e.from.clone(),
            to: e.to.clone(),
        }),
        email_alerts: PrefsJson {
            run_failed: p.run_failed,
            restore_failed: p.restore_failed,
            low_space: p.low_space,
            host_key_changed: p.host_key_changed,
            verification_failed: p.verification_failed,
            run_succeeded: p.run_succeeded,
        },
    }
}

fn corrupt(what: &str) -> RepoError {
    RepoError::Backend(format!("daily settings: {what}"))
}

fn decode(j: DailyJson) -> Result<DailySettings, RepoError> {
    let conditions = RunConditions::new(
        j.conditions.ac_power_only,
        j.conditions.avoid_metered,
        j.conditions.ssids,
    )
    .map_err(|e| corrupt(&e.to_string()))?;
    let email = match j.email {
        None => None,
        Some(e) => Some(EmailServer {
            host: e.host,
            port: e.port,
            security: EmailSecurity::parse(&e.security).ok_or_else(|| corrupt("security"))?,
            user: e.user,
            password: e
                .password_ref
                .map(|r| SecretRef::new(r).map_err(|e| corrupt(&e.to_string())))
                .transpose()?,
            from: e.from,
            to: e.to,
        }),
    };
    let p = j.email_alerts;
    Ok(DailySettings {
        conditions,
        wake_for_copies: j.wake_for_copies,
        report: ReportSchedule {
            enabled: j.report.enabled,
            frequency: ReportFrequency::parse(&j.report.frequency)
                .ok_or_else(|| corrupt("frequency"))?,
            weekday: j.report.weekday.clamp(1, 7),
            day_of_month: j.report.day_of_month.clamp(1, 28),
            hour: j.report.hour.min(23),
            minute: j.report.minute.min(59),
            notify: j.report.notify,
            email: j.report.email,
            webhook: j.report.webhook,
        },
        email,
        email_alerts: NotificationPrefs {
            run_failed: p.run_failed,
            restore_failed: p.restore_failed,
            low_space: p.low_space,
            host_key_changed: p.host_key_changed,
            verification_failed: p.verification_failed,
            run_succeeded: p.run_succeeded,
        },
    })
}

/// SQLite [`DailyStore`].
#[derive(Debug, Clone)]
pub struct SqliteDailyStore {
    db: Database,
}

impl SqliteDailyStore {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn value(&self, key: &'static str) -> Result<Option<String>, RepoError> {
        read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_scalar("SELECT value_json FROM settings WHERE key = ?")
                    .bind(key)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await
    }

    async fn put(&self, key: &'static str, value: String) -> Result<(), RepoError> {
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO settings (key, value_json) VALUES (?, ?)
                     ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
                )
                .bind(key)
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

#[async_trait]
impl DailyStore for SqliteDailyStore {
    async fn settings(&self) -> Result<DailySettings, RepoError> {
        match self.value(SETTINGS).await? {
            Some(raw) => decode(from_json(&raw)?),
            None => Ok(DailySettings::default()),
        }
    }

    async fn save_settings(&self, settings: &DailySettings) -> Result<(), RepoError> {
        self.put(SETTINGS, to_json(&encode(settings))?).await
    }

    async fn report_sent_at(&self) -> Result<Option<DateTime<Utc>>, RepoError> {
        match self.value(REPORT_SENT_AT).await? {
            Some(raw) => Ok(Some(parse_ts(&from_json::<String>(&raw)?)?)),
            None => Ok(None),
        }
    }

    async fn set_report_sent_at(&self, at: DateTime<Utc>) -> Result<(), RepoError> {
        self.put(REPORT_SENT_AT, to_json(&ts(at))?).await
    }
}
