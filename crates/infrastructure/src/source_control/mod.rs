//! SourceControl (SDD §6.14, §11.6): the adapters of the Git view.
//!
//! - [`SshRemoteCommand`] / [`LocalRemoteCommand`]: `RemoteCommand` (SSH exec with the login
//!   of the SFTP access; processes on this computer). Never a shell line built by a caller.
//! - [`CliGitReader`] / [`CliGitOperator`]: Commands mode, `git` on the server.
//! - [`ReadOnlyGitReader`]: ReadOnly mode, `.git` mirrored incrementally and read with `gix`.
//! - SQLite: [`SqliteGitRepositoryRepository`] and [`SqliteCapabilityStore`].

pub(crate) mod activity;
mod cli;
mod convert;
mod exec;
pub(crate) mod model;
mod readonly;
mod repos;

use std::path::Path;
use std::sync::Arc;

use arka_application::ports::ConnectorRegistry;
use arka_application::source_control::ports::{GitEngines, RemoteCommands};

pub use cli::{CliGitOperator, CliGitReader};
pub use exec::{LocalRemoteCommand, SshRemoteCommand};
pub use readonly::ReadOnlyGitReader;
pub use repos::{SqliteCapabilityStore, SqliteGitRepositoryRepository};

/// The executors of every access that can run commands.
#[must_use]
pub fn default_commands() -> RemoteCommands {
    RemoteCommands::new(vec![
        Arc::new(SshRemoteCommand::new()),
        Arc::new(LocalRemoteCommand),
    ])
}

/// Readers of both modes and the operator. `cache_root` keeps the read-only mirrors.
#[must_use]
pub fn default_engines(
    commands: &RemoteCommands,
    connectors: Arc<ConnectorRegistry>,
    cache_root: &Path,
) -> GitEngines {
    GitEngines {
        commands: Arc::new(CliGitReader::new(commands.clone())),
        read_only: Arc::new(ReadOnlyGitReader::new(connectors, cache_root)),
        operator: Arc::new(CliGitOperator::new(commands.clone())),
    }
}
