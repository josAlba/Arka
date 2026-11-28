//! Daily operations (SDD §10.12–§10.14): the settings store, the read side of the report and the
//! calendar, `~/.ssh/config`, the SMTP client, the power and network of this computer, the
//! volume snapshots of Windows and the background work (report and wake-up).

pub mod power;
pub mod reader;
pub mod runtime;
pub mod smtp;
pub mod snapshots;
pub mod ssh_config;
pub mod store;

#[cfg(test)]
mod tests;

pub use power::HostPowerConditions;
pub use reader::SqliteDailyReader;
pub use runtime::{DAILY_TICK, ReportScheduler, WakePlanner};
pub use smtp::SmtpEmailSender;
pub use snapshots::HostSourceSnapshots;
pub use ssh_config::FileSshConfig;
pub use store::SqliteDailyStore;
