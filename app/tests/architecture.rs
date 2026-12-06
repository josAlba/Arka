//! Architecture rules (AGENTS.md §4), checked on every `cargo test`.
//!
//! - **Dependency rule** (hexagonal / DIP): `domain` ← `application` ← `infrastructure` ← `app`,
//!   with `engines` and `dedup` independent of the domain (`infrastructure → dedup`) and the
//!   `arka-restore` CLI on `dedup` only.
//!   Checked on the real dependency graph (`cargo metadata`).
//! - **Pure domain** (DDD): no I/O, no async runtime, no clock, no serialization (pure value
//!   types such as `std::net::IpAddr` are fine).
//! - **Ports, not implementations** (DIP): the application layer never touches the file
//!   system, processes, SQL or the wall clock directly; it goes through its ports.
//! - **CQRS**: query handlers never save aggregates nor dispatch commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Direct normal (non-dev, non-build) dependencies of a workspace package:
/// name → optional?
fn direct_deps(package: &str) -> Vec<(String, bool)> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(workspace_root())
        .output()
        .expect("cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let pkg = meta["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == package)
        .unwrap_or_else(|| panic!("package {package} not found"));
    pkg["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"].is_null())
        .map(|d| {
            (
                d["name"].as_str().unwrap().to_owned(),
                d["optional"].as_bool().unwrap_or(false),
            )
        })
        .collect()
}

fn names(deps: &[(String, bool)]) -> BTreeSet<String> {
    deps.iter().map(|(n, _)| n.clone()).collect()
}

fn assert_none_of(package: &str, forbidden: &[&str]) {
    let deps = names(&direct_deps(package));
    let hits: Vec<_> = forbidden.iter().filter(|f| deps.contains(**f)).collect();
    assert!(
        hits.is_empty(),
        "{package} must not depend on {hits:?} (AGENTS.md §4.1)"
    );
}

#[test]
fn domain_only_uses_pure_crates() {
    let allowed: BTreeSet<&str> = ["thiserror", "arka-time", "uuid", "croner", "globset"].into();
    let extra: Vec<_> = names(&direct_deps("arka-domain"))
        .into_iter()
        .filter(|d| !allowed.contains(d.as_str()))
        .collect();
    assert!(
        extra.is_empty(),
        "arka-domain may only depend on pure crates {allowed:?}; found {extra:?}. \
         Put I/O in infrastructure behind a port (AGENTS.md §4.1)"
    );
}

#[test]
fn application_depends_on_ports_not_implementations() {
    assert_none_of(
        "arka-application",
        &[
            "arka-infrastructure",
            "arka-engines",
            "arka-app",
            "tokio",
            "sqlx",
            "tauri",
            "russh",
            "russh-sftp",
            "mysql_async",
            "zip",
            "keyring",
            "reqwest",
            "image",
        ],
    );
    // Serialization only behind the optional `ipc` feature.
    for (name, optional) in direct_deps("arka-application") {
        if matches!(name.as_str(), "serde" | "serde_json" | "specta") {
            assert!(
                optional,
                "{name} must stay optional (feature `ipc`) in arka-application"
            );
        }
    }
}

#[test]
fn platform_knows_nothing_about_arka() {
    // ADR-012: the FFI crate exposes plain functions; it never sees the layers above.
    assert_none_of(
        "arka-platform",
        &[
            "arka-domain",
            "arka-application",
            "arka-infrastructure",
            "arka-engines",
            "arka-app",
            "tauri",
        ],
    );
}

#[test]
fn engines_know_nothing_about_the_domain() {
    assert_none_of(
        "arka-engines",
        &[
            "arka-domain",
            "arka-application",
            "arka-infrastructure",
            "arka-app",
            // Database clients (mysql_async, sqlx with Postgres) are fine: engines are the
            // low-level protocol layer. What they must never see is the domain or the app.
            "tauri",
        ],
    );
}

#[test]
fn dedup_knows_nothing_about_the_domain() {
    // ADR-013: the format of deduplicated repositories is a synchronous, network-free
    // library (like `engines`) that `infrastructure` and the `arka-restore` CLI build on.
    assert_none_of(
        "arka-dedup",
        &[
            "arka-domain",
            "arka-application",
            "arka-infrastructure",
            "arka-engines",
            "arka-platform",
            "arka-app",
            "tauri",
            // No async runtime and no network.
            "tokio",
            "hyper",
            "russh",
            "sqlx",
        ],
    );
}

#[test]
fn arka_restore_knows_nothing_about_the_domain_nor_tauri() {
    // ADR-013 point 8: the recovery CLI stands alone on the format crate (no app, no Tauri,
    // no network), so it runs on any computer with just the backups. Its only Arka
    // dependency, `arka-dedup`, is checked above.
    assert_none_of(
        "arka-restore",
        &[
            "arka-domain",
            "arka-application",
            "arka-infrastructure",
            "arka-engines",
            "arka-platform",
            "arka-app",
            "tauri",
            "specta",
            "tokio",
            "hyper",
            "russh",
            "sqlx",
            "reqwest",
        ],
    );
}

#[test]
fn infrastructure_never_depends_on_the_app_shell() {
    assert_none_of("arka-infrastructure", &["arka-app", "tauri"]);
}

/// Production source of a crate folder: `.rs` files, without `testing/` folders and
/// without the `#[cfg(test)]` module at the end of each file.
fn production_sources(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path
                    .file_name()
                    .is_some_and(|n| n == "testing" || n == "tests")
                {
                    continue;
                }
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with("tests.rs"))
            {
                let text = fs::read_to_string(&path).unwrap();
                let prod = match text.find("#[cfg(test)]") {
                    Some(i) => text[..i].to_owned(),
                    None => text,
                };
                out.push((path, prod));
            }
        }
    }
    out
}

fn assert_sources_avoid(dir: &str, forbidden: &[&str], why: &str) {
    let root = workspace_root().join(dir);
    let mut hits = Vec::new();
    for (path, text) in production_sources(&root) {
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for f in forbidden {
                if code.contains(f) {
                    hits.push(format!(
                        "{}:{}: `{f}`",
                        path.strip_prefix(workspace_root()).unwrap().display(),
                        n + 1
                    ));
                }
            }
        }
    }
    assert!(hits.is_empty(), "{why}:\n{}", hits.join("\n"));
}

#[test]
fn domain_is_pure() {
    assert_sources_avoid(
        "crates/domain/src",
        &[
            "tokio",
            "sqlx",
            "std::fs",
            "TcpStream",
            "TcpListener",
            "UdpSocket",
            "ToSocketAddrs",
            "std::process",
            "Timestamp::now()",
            "Local::now()",
            "serde",
            "async fn",
        ],
        "The domain has no I/O, no async, no clock and no serialization (time comes in as `now`)",
    );
}

#[test]
fn application_goes_through_ports() {
    assert_sources_avoid(
        "crates/application/src",
        &[
            "Timestamp::now()",
            "Local::now()",
            "std::fs",
            "tokio::fs",
            "std::process",
            "sqlx",
            "TcpStream",
            "TcpListener",
        ],
        "The application layer uses its ports (Clock, StagingArea, RemoteCommand…), never the OS directly",
    );
}

#[test]
fn query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/queries",
        &[
            ".save(",
            ".delete(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
        ],
        "CQRS: a query never changes state (no saves, deletes or commands)",
    );
}

/// The queries of the operations context (SDD §10.8) live with their context; the same CQRS
/// rule applies to them.
#[test]
fn ops_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/ops/queries",
        &[
            ".save(",
            ".delete(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".put(",
        ],
        "CQRS: a query never changes state (no saves, deletes, secrets or commands)",
    );
}

/// The queries of the Containers context (ADR-010) live with their context: they read the
/// read models and, for the detail, the live inspector, but never write or observe.
#[test]
fn container_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/containers/queries",
        &[
            ".save(",
            ".delete(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".observe(",
            ".set_paused(",
        ],
        "CQRS: a query never changes state (no saves, deletes, observations or commands)",
    );
}

/// The queries of the SourceControl context (SDD §6.14) read the servers live, but never
/// save, run an operation, stash, launch a backup nor store a capability.
#[test]
fn git_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/source_control/queries",
        &[
            ".save(",
            ".delete(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".apply(",
            ".stash(",
            ".launch(",
            ".put(",
            "record_operation",
        ],
        "CQRS: a query never changes state (no saves, operations, stashes, backups or commands)",
    );
}

/// The queries of the file explorer (SDD §14.12) read the servers live (through `RemoteFs`),
/// the queue and the indexes, but never write a file, create, rename or remove anything,
/// queue a transfer nor leave an entry in the activity log.
#[test]
fn file_explorer_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/files/queries",
        &[
            ".save(",
            ".delete(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".write_atomic(",
            ".create_dir(",
            ".rename(",
            ".remove(",
            ".enqueue(",
            ".cancel(",
            ".retry(",
            ".record(",
            "audit(",
        ],
        "CQRS: a query never changes state (no writes, folders, renames, removals, transfers or audit entries)",
    );
}

/// The queries of the space watch (SDD §10.9) read `rm_space` and the configuration of the
/// watches: they never measure, observe nor save.
#[test]
fn space_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/space/queries",
        &[
            ".save(",
            ".delete(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".observe(",
            ".measure(",
            ".configure(",
            "record(",
        ],
        "CQRS: a query never changes state (no saves, measures, observations or commands)",
    );
}

/// The queries of the Storage context (SDD §9.3) read `rm_destinations`, the copies of
/// `rm_versions` and the volumes live: they never save, deliver, eject nor mark anything.
#[test]
fn storage_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/storage/queries",
        &[
            ".save(",
            ".delete(",
            "store_secrets",
            ".store_index(",
            ".remove_orphans(",
            ".eject(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".mark_",
            ".deliver_now(",
            // Transfers and the maximum space (SDD §6.11.2, §6.11.3): previews only.
            ".submit(",
            ".cancel(",
            "set_quota(",
            "observe_quota",
            "enforce_quota",
            "release_transferred",
            // Encryption and recovery (SDD §16.1, §16.2): a query never writes keys,
            // snapshots or the keychain, nor unlocks anything.
            ".write_meta(",
            "write_keys",
            ".enable_encryption(",
            ".disable_encryption(",
            ".rotate_key(",
            ".password_changed(",
            "keys.unlock(",
            "keys.remember(",
            "keys.forget(",
            "keys.put(",
            "seal_identity",
            ".encrypt_file(",
        ],
        "CQRS: a query never changes state (no saves, deliveries, ejects or status changes)",
    );
}

/// The queries of the notification centre (SDD §10.10) only read `rm_alerts`.
#[test]
fn alert_query_handlers_never_write() {
    for file in ["list_alerts.rs", "get_alert_summary.rs"] {
        let path = workspace_root()
            .join("crates/application/src/ops/queries")
            .join(file);
        let source = std::fs::read_to_string(&path).expect("query source");
        for forbidden in [
            ".save(",
            ".remove(",
            ".mark_read(",
            ".resolve(",
            ".apply(",
            ".dispatch(",
        ] {
            assert!(
                !source.contains(forbidden),
                "{file} contains {forbidden}: a query never changes state"
            );
        }
    }
}

/// The queries of Arka in the background (SDD §14.15) read the schematic, the alerts and the
/// pause: they never pause, resume, launch a copy nor write the activity log.
#[test]
fn background_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/background/queries",
        &[
            ".save(",
            ".delete(",
            ".set(",
            ".expire(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".record(",
            ".submit(",
        ],
        "CQRS: a query never changes state (no pause, resume, runs or activity entries)",
    );
}

/// The queries of the daily operations (SDD §10.12–§10.14) never change anything: no settings, no
/// e-mail, no scripts, no servers.
#[test]
fn daily_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/daily/queries",
        &[
            ".save(",
            ".save_settings(",
            ".set_report_sent_at(",
            ".delete(",
            ".put(",
            ".send(",
            ".schedule_wake(",
            ".cancel_wake(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            ".record(",
            ".run(",
        ],
        "CQRS: a query never changes state (no settings, e-mails, wake-ups, scripts or activity)",
    );
}

/// The query of the interface preferences (SDD §14.3 "Disposición personal") only reads the
/// stored JSON: it never writes it, not even to tidy it up.
#[test]
fn ui_prefs_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/ui_prefs/queries",
        &[
            ".put(",
            ".save(",
            ".delete(",
            "CommandBus",
            ".dispatch(",
            ".record(",
        ],
        "CQRS: a query never changes state (no preference is written)",
    );
}

/// The queries of the restore drills (SDD §10.11) read the settings, the history and the
/// progress: they never queue, cancel or record a drill, nor save settings.
#[test]
fn drill_query_handlers_never_write() {
    assert_sources_avoid(
        "crates/application/src/drill/queries",
        &[
            ".save(",
            ".save_settings(",
            ".save_plan(",
            ".submit(",
            ".cancel(",
            ".queued(",
            ".finished(",
            ".begin(",
            ".end(",
            "CommandBus",
            ".dispatch(",
            "pull_events",
            "enqueue(",
        ],
        "CQRS: a query never changes state (no drills queued, cancelled or recorded)",
    );
}
