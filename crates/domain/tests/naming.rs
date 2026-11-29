//! `VersionNamer` and the repository folder of a plan.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use arka_domain::inventory::AccessKind;
use arka_domain::services::VersionNamer;
use arka_domain::tasks::{DbName, RemotePath, RepoSubdir, Source, TableSelection};
use chrono::{TimeZone, Utc};
use common::at;
use pretty_assertions::assert_eq;

#[test]
fn names_are_utc_and_sortable() {
    let created = Utc.with_ymd_and_hms(2026, 11, 26, 3, 15, 0).unwrap();
    assert_eq!(
        VersionNamer::name::<&str>(created, &[]),
        "2026-11-26_031500.zip"
    );
    let earlier = VersionNamer::name::<&str>(at(2026, 11, 25, 23, 59), &[]);
    assert!(earlier.as_str() < "2026-11-26_031500.zip");
}

#[test]
fn collisions_get_a_suffix() {
    let created = at(2026, 11, 26, 3, 15);
    let existing = ["2026-11-26_031500.zip", "2026-11-26_031500_2.zip"];
    assert_eq!(
        VersionNamer::name(created, &existing),
        "2026-11-26_031500_3.zip"
    );
    assert_eq!(
        VersionNamer::name(created, &["2026-11-26_031500.zip".to_owned()]),
        "2026-11-26_031500_2.zip"
    );
}

#[test]
fn names_parse_back() {
    let created = at(2026, 11, 26, 3, 15);
    assert_eq!(
        VersionNamer::parse_created_at("2026-11-26_031500.zip"),
        Some(created)
    );
    assert_eq!(
        VersionNamer::parse_created_at("2026-11-26_031500_12.zip"),
        Some(created)
    );
    assert_eq!(
        VersionNamer::parse_created_at("2026-11-26_031500_.zip"),
        None
    );
    assert_eq!(VersionNamer::parse_created_at("notes.zip"), None);
    assert_eq!(
        VersionNamer::parse_created_at("2026-11-26_031500.zip.partial"),
        None
    );
}

#[test]
fn repo_subdir_is_deterministic() {
    let db = Source::Database {
        access: AccessKind::MySql,
        database: DbName::new("shop").unwrap(),
        selection: TableSelection::all(),
        container: None,
        file: None,
    };
    let files = Source::Files {
        access: AccessKind::Sftp,
        root: RemotePath::new("/var/www/").unwrap(),
        include: vec![],
        exclude: vec![],
        follow_symlinks: false,
        preserve_metadata: true,
        volume: None,
        selection: arka_domain::tasks::FileSelectionOptions::default(),
        docker_volume: None,
    };
    assert_eq!(
        RepoSubdir::derive("web-01", &db).unwrap().as_str(),
        "web-01/db-shop"
    );
    assert_eq!(
        RepoSubdir::derive("web-01", &files).unwrap().as_str(),
        "web-01/files-var-www"
    );
    assert_eq!(
        RepoSubdir::derive("CRM DB", &db).unwrap().as_str(),
        "crm-db/db-shop"
    );
}
