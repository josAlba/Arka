//! Commands of the daily operations.

mod import_ssh_hosts;
mod send_report_now;
mod set_email_password;
mod test_email;
mod test_hook;
mod update_daily_settings;

pub use import_ssh_hosts::{ImportSshHosts, ImportSshHostsHandler};
pub use send_report_now::{SendReportNow, SendReportNowHandler};
pub use set_email_password::{EMAIL_PASSWORD_REF, SetEmailPassword, SetEmailPasswordHandler};
pub use test_email::{TestEmail, TestEmailHandler, email_error};
pub use test_hook::{TestHook, TestHookHandler};
pub use update_daily_settings::{UpdateDailySettings, UpdateDailySettingsHandler};
