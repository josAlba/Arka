//! Application layer of Arka: CQRS (commands, queries and buses), ports, the backup pipeline
//! and the projector contract (SDD §9–§11).
//!
//! - [`bus`]: `CommandBus` / `QueryBus` with middlewares (tracing → validation → transaction).
//! - [`ports`]: traits implemented by the infrastructure (repositories, readers, connectors,
//!   archiver, version store, keychain, clock…).
//! - [`commands`] and [`queries`]: one use case per file, each with its handler.
//! - [`execution`]: the `BackupPipeline` (phases of SDD §10.2) and in-memory progress.
//! - [`projections`]: the `Projector` trait and the read models the queries need.
//! - [`dto`]: query outputs and UI event payloads (the UI contract; `ipc` feature).
//!
//! The crate has no runtime: no tokio, no sqlx, no tauri.

pub mod background;
pub mod bandwidth;
pub mod bus;
pub(crate) mod catalog_update;
pub mod commands;
pub mod containers;
pub mod context;
pub mod daily;
pub mod drill;
pub mod dto;
pub mod error;
pub mod execution;
pub mod explorer;
pub mod files;
pub mod format;
pub mod ignore;
pub mod ops;
pub mod ports;
pub mod projections;
pub mod queries;
pub mod source_control;
pub mod space;
pub mod stats;
pub mod storage;
mod support;
pub mod terminal;
pub mod ui_prefs;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use context::{AppContext, FireCalendar};
pub use error::{AppError, ConfigProblem, ConflictKind, CryptoProblem};
pub use support::resolve_access;
