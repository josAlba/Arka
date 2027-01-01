//! The windows get only the commands their capability lists (`app/build.rs` declares the
//! app's commands to Tauri's ACL): the main window all of them, the tray panel a few.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

fn app_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The commands of `collect_commands!` (the same reading as `app/build.rs`).
fn registered() -> BTreeSet<String> {
    let source = fs::read_to_string(app_dir().join("src/ipc/mod.rs")).unwrap();
    let start = source.find("collect_commands![").unwrap() + "collect_commands![".len();
    let body = &source[start..];
    let body = &body[..body.find(']').unwrap()];
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//"))
        .map(|l| {
            l.trim_end_matches(',')
                .rsplit("::")
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn permissions(capability: &str) -> Vec<String> {
    let text = fs::read_to_string(app_dir().join("capabilities").join(capability)).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    json["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_tray_panel_gets_only_the_commands_it_uses() {
    let commands: BTreeSet<String> = permissions("tray-panel.json")
        .into_iter()
        .filter(|p| !p.starts_with("core:"))
        .collect();
    let expected: BTreeSet<String> = [
        "get_tray_status",
        "pause_schedule",
        "resume_schedule",
        "run_all_plans_now",
        "cancel_run",
        "cancel_restore",
        "open_main_window",
        "resize_tray_panel",
        "hide_tray_panel",
        "get_update_status",
    ]
    .iter()
    .map(|c| format!("allow-{}", c.replace('_', "-")))
    .collect();
    assert_eq!(commands, expected);
    let registered = registered();
    for permission in &commands {
        let command = permission.trim_start_matches("allow-").replace('-', "_");
        assert!(registered.contains(&command), "{command} is not registered");
    }
    assert!(
        !permissions("tray-panel.json").contains(&"main-window".to_owned()),
        "the tray panel must not get every command"
    );
}

#[test]
fn the_main_window_gets_every_registered_command() {
    assert!(permissions("main.json").contains(&"main-window".to_owned()));
    // Written by build.rs before this test is compiled.
    let set = fs::read_to_string(app_dir().join("permissions/generated/main-window.toml"))
        .expect("app/build.rs writes permissions/generated/main-window.toml");
    let registered = registered();
    assert!(
        registered.len() > 100,
        "the parser found {}",
        registered.len()
    );
    for command in &registered {
        let permission = format!("\"allow-{}\"", command.replace('_', "-"));
        assert!(
            set.contains(&permission),
            "{permission} missing from main-window"
        );
    }
    let listed = set.matches("\"allow-").count();
    assert_eq!(listed, registered.len(), "one permission per command");
}
