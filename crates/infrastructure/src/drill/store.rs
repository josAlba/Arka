//! The drills in SQLite (migration 0018): the global settings (`settings`, key `drill`),
//! the settings of each task (`drill_plan_settings`), the finished drills (`drills`, with
//! their events in the outbox in the same transaction) and the journal of the drills in
//! progress (`drill_journal`).

use arka_time::Timestamp;
use std::collections::BTreeMap;

use arka_application::drill::ports::{
    DrillJournal, DrillRepository, DrillSettings, DrillStore, JournalEntry, PlanDrillSettings,
    TestDatabase,
};
use arka_application::ports::RepoError;
use arka_domain::drill::{
    DrillOutcome, DrillParts, LastDrill, PlanCadence, RestoreDrill, TestServerChoice,
};
use arka_domain::inventory::AccessKind;
use arka_domain::shared::{DrillId, PlanId, ServerId};
use arka_domain::tasks::DbName;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::persistence::Database;
use crate::persistence::codec::{
    corrupt, db_err, from_json, int, parse, parse_ts, to_json, ts, uint, valid,
};
use crate::persistence::repos::outbox::{encode_all, insert_events};
use crate::persistence::tx::{read, write};

const SETTINGS: &str = "drill";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SettingsJson {
    enabled: bool,
    every_days: u16,
    #[serde(default)]
    test_server: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TestJson {
    server: String,
    access: String,
    database: String,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct SqliteDrillStore {
    db: Database,
}

impl SqliteDrillStore {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl DrillStore for SqliteDrillStore {
    async fn settings(&self) -> Result<DrillSettings, RepoError> {
        let raw: Option<String> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_scalar("SELECT value_json FROM settings WHERE key = ?")
                    .bind(SETTINGS)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        let Some(raw) = raw else {
            return Ok(DrillSettings::default());
        };
        let json: SettingsJson = from_json(&raw)?;
        Ok(DrillSettings {
            enabled: json.enabled,
            every_days: json.every_days,
            test_server: json.test_server.as_deref().map(parse).transpose()?,
        })
    }

    async fn save_settings(&self, settings: &DrillSettings) -> Result<(), RepoError> {
        let value = to_json(&SettingsJson {
            enabled: settings.enabled,
            every_days: settings.every_days,
            test_server: settings.test_server.map(|s| s.to_string()),
        })?;
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO settings (key, value_json) VALUES (?, ?)
                     ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
                )
                .bind(SETTINGS)
                .bind(value)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn plans(&self) -> Result<BTreeMap<PlanId, PlanDrillSettings>, RepoError> {
        let rows: Vec<(String, String, Option<i64>, String, Option<String>)> =
            read(&self.db, |c| {
                Box::pin(async move {
                    sqlx::query_as(
                        "SELECT plan_id, cadence, every_days, test_mode, test_server_id
                         FROM drill_plan_settings",
                    )
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)
                })
            })
            .await?;
        let mut out = BTreeMap::new();
        for (plan, cadence, days, mode, server) in rows {
            let days = days
                .map(|d| u16::try_from(d).map_err(|_| corrupt("every_days")))
                .transpose()?;
            let cadence = match (cadence.as_str(), days) {
                ("off", _) => PlanCadence::Off,
                ("every", Some(d)) => PlanCadence::Every(d),
                _ => PlanCadence::Inherit,
            };
            let test_server = match (mode.as_str(), server) {
                ("none", _) => TestServerChoice::None,
                ("server", Some(id)) => TestServerChoice::Server(parse::<ServerId>(&id)?),
                _ => TestServerChoice::Inherit,
            };
            out.insert(
                parse::<PlanId>(&plan)?,
                PlanDrillSettings {
                    cadence,
                    test_server,
                },
            );
        }
        Ok(out)
    }

    async fn save_plan(&self, plan: PlanId, settings: &PlanDrillSettings) -> Result<(), RepoError> {
        let plan = plan.to_string();
        if settings.is_default() {
            return write(&self.db, move |c| {
                Box::pin(async move {
                    sqlx::query("DELETE FROM drill_plan_settings WHERE plan_id = ?")
                        .bind(plan)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                    Ok(())
                })
            })
            .await;
        }
        let (cadence, days) = match settings.cadence {
            PlanCadence::Inherit => ("inherit", None),
            PlanCadence::Off => ("off", None),
            PlanCadence::Every(d) => ("every", Some(i64::from(d))),
        };
        let (mode, server) = match settings.test_server {
            TestServerChoice::Inherit => ("inherit", None),
            TestServerChoice::None => ("none", None),
            TestServerChoice::Server(id) => ("server", Some(id.to_string())),
        };
        let now = ts(Timestamp::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO drill_plan_settings
                        (plan_id, cadence, every_days, test_mode, test_server_id, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?)
                     ON CONFLICT (plan_id) DO UPDATE SET
                        cadence = excluded.cadence, every_days = excluded.every_days,
                        test_mode = excluded.test_mode,
                        test_server_id = excluded.test_server_id,
                        updated_at = excluded.updated_at",
                )
                .bind(plan)
                .bind(cadence)
                .bind(days)
                .bind(mode)
                .bind(server)
                .bind(now)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}

#[derive(sqlx::FromRow)]
struct DrillRow {
    id: String,
    version_id: String,
    plan_id: String,
    server_id: String,
    version_created_at: String,
    trigger: String,
    method: String,
    outcome: String,
    detail: Option<String>,
    checked: i64,
    total: i64,
    reduced: bool,
    findings_json: String,
    started_at: String,
    finished_at: String,
}

impl DrillRow {
    fn into_domain(self) -> Result<RestoreDrill, RepoError> {
        Ok(RestoreDrill::restore(DrillParts {
            id: parse(&self.id)?,
            version: parse(&self.version_id)?,
            version_created_at: parse_ts(&self.version_created_at)?,
            plan: parse(&self.plan_id)?,
            server: parse(&self.server_id)?,
            trigger: valid(self.trigger.parse())?,
            method: valid(self.method.parse())?,
            outcome: valid(DrillOutcome::from_parts(
                &self.outcome,
                self.detail.as_deref(),
            ))?,
            checked: uint(self.checked)?,
            total: uint(self.total)?,
            reduced: self.reduced,
            findings: from_json(&self.findings_json)?,
            started_at: parse_ts(&self.started_at)?,
            finished_at: parse_ts(&self.finished_at)?,
        }))
    }
}

impl SqliteDrillStore {
    /// Every drill of a version, oldest first (tests and diagnostics).
    ///
    /// # Errors
    /// The database failed.
    pub async fn of_version(
        &self,
        version: arka_domain::shared::VersionId,
    ) -> Result<Vec<RestoreDrill>, RepoError> {
        let version = version.to_string();
        let rows: Vec<DrillRow> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT id, version_id, plan_id, server_id, version_created_at, trigger,
                            method, outcome, detail, checked, total, reduced, findings_json,
                            started_at, finished_at
                     FROM drills WHERE version_id = ? ORDER BY finished_at, id",
                )
                .bind(version)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter().map(DrillRow::into_domain).collect()
    }
}

#[async_trait]
impl DrillRepository for SqliteDrillStore {
    async fn save(&self, drill: &mut RestoreDrill) -> Result<(), RepoError> {
        let events = encode_all(&drill.pull_events())?;
        let row = (
            drill.id().to_string(),
            drill.version().to_string(),
            drill.plan().to_string(),
            drill.server().to_string(),
            ts(drill.version_created_at()),
            drill.trigger().as_str(),
            drill.method().as_str(),
            drill.outcome().kind(),
            drill.outcome().detail(),
            int(drill.checked())?,
            int(drill.total())?,
            drill.is_reduced(),
            to_json(&drill.findings())?,
            ts(drill.started_at()),
            ts(drill.finished_at()),
        );
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO drills (id, version_id, plan_id, server_id, version_created_at,
                        trigger, method, outcome, detail, checked, total, reduced,
                        findings_json, started_at, finished_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(row.0)
                .bind(row.1)
                .bind(row.2)
                .bind(row.3)
                .bind(row.4)
                .bind(row.5)
                .bind(row.6)
                .bind(row.7)
                .bind(row.8)
                .bind(row.9)
                .bind(row.10)
                .bind(row.11)
                .bind(row.12)
                .bind(row.13)
                .bind(row.14)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                insert_events(c, &events).await
            })
        })
        .await
    }

    async fn last_by_plan(&self) -> Result<BTreeMap<PlanId, LastDrill>, RepoError> {
        let rows: Vec<(String, String, String)> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT d.plan_id, d.finished_at, d.outcome FROM drills d
                     WHERE d.id = (SELECT x.id FROM drills x WHERE x.plan_id = d.plan_id
                                   ORDER BY x.finished_at DESC, x.id DESC LIMIT 1)",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(plan, at, outcome)| {
                Ok((
                    parse::<PlanId>(&plan)?,
                    LastDrill {
                        at: parse_ts(&at)?,
                        skipped: outcome == "skipped",
                    },
                ))
            })
            .collect()
    }
}

fn access_str(kind: AccessKind) -> &'static str {
    match kind {
        AccessKind::Postgres => "postgres",
        _ => "mysql",
    }
}

#[async_trait]
impl DrillJournal for SqliteDrillStore {
    async fn begin(&self, entry: &JournalEntry) -> Result<(), RepoError> {
        let test = entry
            .test_database
            .as_ref()
            .map(|t| {
                to_json(&TestJson {
                    server: t.server.to_string(),
                    access: access_str(t.access).to_owned(),
                    database: t.database.as_str().to_owned(),
                })
            })
            .transpose()?;
        let row = (
            entry.drill.to_string(),
            entry.version.to_string(),
            test,
            ts(entry.started_at),
        );
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO drill_journal (drill_id, version_id, test_json, started_at)
                     VALUES (?, ?, ?, ?) ON CONFLICT (drill_id) DO NOTHING",
                )
                .bind(row.0)
                .bind(row.1)
                .bind(row.2)
                .bind(row.3)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn end(&self, drill: DrillId) -> Result<(), RepoError> {
        let id = drill.to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM drill_journal WHERE drill_id = ?")
                    .bind(id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn leftovers(&self) -> Result<Vec<JournalEntry>, RepoError> {
        let rows: Vec<(String, String, Option<String>, String)> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT drill_id, version_id, test_json, started_at FROM drill_journal
                     ORDER BY started_at",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(drill, version, test, started_at)| {
                let test_database = test
                    .map(|raw| -> Result<TestDatabase, RepoError> {
                        let t: TestJson = from_json(&raw)?;
                        Ok(TestDatabase {
                            server: parse(&t.server)?,
                            access: if t.access == "postgres" {
                                AccessKind::Postgres
                            } else {
                                AccessKind::MySql
                            },
                            database: valid(DbName::new(t.database))?,
                        })
                    })
                    .transpose()?;
                Ok(JournalEntry {
                    drill: parse(&drill)?,
                    version: parse(&version)?,
                    test_database,
                    started_at: parse_ts(&started_at)?,
                })
            })
            .collect()
    }
}
