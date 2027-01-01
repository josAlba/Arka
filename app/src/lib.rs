//! Arka's desktop app (Tauri 2): composition root, IPC, UI events and menu bar.
//!
//! - [`wiring`]: [`wiring::Backend`], independent of Tauri (headless tests).
//! - [`events`]: backend → UI events with the names of the contract.
//! - [`ipc`]: one Tauri command per CQRS command or query, and the specta builder of
//!   `ui/src/bindings.ts`.
//! - [`updates`]: signed automatic updates.
//! - [`tray`] and [`power`]: menu bar, login item, background life.

pub mod app;
pub mod bandwidth_runtime;
pub mod daily_runtime;
pub mod drill_runtime;
pub mod events;
pub mod ipc;
pub mod logging;
pub mod ops_runtime;
pub mod power;
pub mod snapshot_runtime;
pub mod space_runtime;
pub mod storage_runtime;
pub mod tray;
pub mod updates;
pub mod wiring;

pub use app::run;
pub use wiring::{AppPaths, Backend, BackendConfig, BackendError};
