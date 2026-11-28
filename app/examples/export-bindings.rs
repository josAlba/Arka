//! Writes `ui/src/bindings.ts` (commands, events and types of the IPC contract).
//!
//! `cargo run -p arka-app --example export-bindings [-- <path>]`
//!
//! While `ui/package.json` does not depend on `@tauri-apps/api`, the file is marked
//! `// @ts-nocheck` so the UI keeps type-checking; regenerate after adding the dependency.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn ui_has_tauri_api(ui: &Path) -> bool {
    std::fs::read_to_string(ui.join("package.json"))
        .is_ok_and(|manifest| manifest.contains("\"@tauri-apps/api\""))
}

fn main() -> ExitCode {
    let ui = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui");
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(|| ui.join("src/bindings.ts"), PathBuf::from);
    let no_check = !ui_has_tauri_api(&ui);
    match arka_app::ipc::export_bindings(&path, no_check) {
        Ok(()) => {
            println!(
                "bindings written to {}{}",
                path.display(),
                if no_check { " (@ts-nocheck)" } else { "" }
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cannot export the bindings: {e}");
            ExitCode::FAILURE
        }
    }
}
