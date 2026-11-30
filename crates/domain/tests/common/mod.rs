//! Shared fixtures for the integration tests.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::execution::PlanSnapshot;
use arka_domain::inventory::{
    Access, Host, Port, SecretRef, Server, ServerName, TlsMode, Username,
};
use arka_domain::services::VersionNamer;
use arka_domain::shared::{ByteSize, PlanId, RunId, ServerId, Sha256, VersionId};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, DbName, MisfirePolicy, NewPlan, PlanName, RetentionPolicy, Schedule,
    Source, SourceKind, TableSelection,
};
use chrono::{DateTime, TimeZone, Utc};

pub fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
}

pub fn server() -> Server {
    let mut s = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![Access::MySql {
            port: Port::MYSQL,
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web-01/mysql").unwrap(),
            tls: TlsMode::Preferred,
            tunnel: None,
            certificate: None,
        }],
        vec![],
        at(2026, 1, 1, 0, 0),
    )
    .unwrap();
    s.pull_events();
    s
}

pub fn snapshot(max_retries: u8) -> PlanSnapshot {
    let server = server();
    let options = BackupOptions::new(
        Default::default(),
        Default::default(),
        std::time::Duration::from_secs(10),
        None,
        max_retries,
    )
    .unwrap();
    let plan = BackupPlan::create(
        NewPlan {
            id: PlanId::new(),
            name: PlanName::new("shop (MySQL)").unwrap(),
            source: Source::Database {
                access: arka_domain::inventory::AccessKind::MySql,
                database: DbName::new("shop").unwrap(),
                selection: TableSelection::all(),
                container: None,
                file: None,
            },
            schedule: Schedule::Manual,
            misfire: MisfirePolicy::RunOnce,
            retention: RetentionPolicy::basic(),
            options,
        },
        &server,
        &[],
        at(2026, 1, 1, 0, 0),
    )
    .unwrap();
    PlanSnapshot::capture(&plan, &server).unwrap()
}

/// An available version created at `created_at` with `size` stored bytes.
pub fn version(created_at: DateTime<Utc>, size: u64, pinned: bool) -> BackupVersion {
    let mut v = BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: PlanId::new(),
            server: ServerId::new(),
            run: RunId::new(),
            kind: SourceKind::Database,
            created_at,
            file: RepositoryPath::new(format!(
                "web-01/db-shop/{}",
                VersionNamer::name::<&str>(created_at, &[])
            ))
            .unwrap(),
            original_size: ByteSize::new(size * 4),
            stored_size: ByteSize::new(size),
            sha256: Sha256::new("0".repeat(64)).unwrap(),
            contents: ContentsSummary::Database {
                tables: 1,
                rows: 1,
                excluded_data: vec![],
                server_version: None,
                breakdown: vec![],
            },
            warnings: 0,
            dedup: None,
        },
        created_at,
    );
    if pinned {
        v.pin(created_at).unwrap();
    }
    v.pull_events();
    v
}

/// A Central-European zone for 2026 (CET +01:00, CEST +02:00 from 03-29 01:00Z to
/// 10-25 01:00Z). Ambiguous wall times are reported as `chrono::Local` does on macOS:
/// `Ambiguous(+01:00, +02:00)`, i.e. the *later* instant first.
#[derive(Debug, Clone, Copy)]
pub struct Cet2026;

impl Cet2026 {
    pub fn utc_offset(utc: &chrono::NaiveDateTime) -> chrono::FixedOffset {
        let start = chrono::NaiveDate::from_ymd_opt(2026, 3, 29)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap();
        let end = chrono::NaiveDate::from_ymd_opt(2026, 10, 25)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap();
        let hours = if *utc >= start && *utc < end { 2 } else { 1 };
        chrono::FixedOffset::east_opt(hours * 3600).unwrap()
    }
}

impl chrono::TimeZone for Cet2026 {
    type Offset = chrono::FixedOffset;

    fn from_offset(_: &chrono::FixedOffset) -> Self {
        Self
    }

    fn offset_from_local_date(
        &self,
        local: &chrono::NaiveDate,
    ) -> chrono::LocalResult<chrono::FixedOffset> {
        self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).unwrap())
    }

    fn offset_from_local_datetime(
        &self,
        local: &chrono::NaiveDateTime,
    ) -> chrono::LocalResult<chrono::FixedOffset> {
        let valid: Vec<chrono::FixedOffset> = [1, 2]
            .into_iter()
            .map(|h| chrono::FixedOffset::east_opt(h * 3600).unwrap())
            .filter(|off| Self::utc_offset(&(*local - *off)) == *off)
            .collect();
        match valid.as_slice() {
            [] => chrono::LocalResult::None,
            [one] => chrono::LocalResult::Single(*one),
            [a, b, ..] => chrono::LocalResult::Ambiguous(*a, *b),
        }
    }

    fn offset_from_utc_date(&self, utc: &chrono::NaiveDate) -> chrono::FixedOffset {
        Self::utc_offset(&utc.and_hms_opt(0, 0, 0).unwrap())
    }

    fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> chrono::FixedOffset {
        Self::utc_offset(utc)
    }
}
