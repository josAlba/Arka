//! Contract of Arka in the background (SDD §14.15, §15): `GetTrayStatus` and the pause.

use super::ports::SchedulePause;
use crate::dto::{IdentityDto, SourceKindDto, timestamp};
use crate::ops::alerts::dto::{AlertDto, AlertSummaryDto};

macro_rules! ipc_struct {
    ($(#[$meta:meta])* pub struct $name:ident { $($(#[$fmeta:meta])* pub $field:ident : $ty:ty),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub struct $name { $($(#[$fmeta])* pub $field: $ty),* }
    };
}

ipc_struct!(
    /// The pause of the scheduled copies (`until` absent: until the user resumes).
    pub struct SchedulePauseDto {
        pub since: String,
        pub until: Option<String>,
    }
);

impl From<SchedulePause> for SchedulePauseDto {
    fn from(p: SchedulePause) -> Self {
        Self {
            since: timestamp(p.since),
            until: p.until.map(timestamp),
        }
    }
}

ipc_struct!(
    /// How the tasks are, counted by the state of their line (SDD §14.3).
    pub struct TrayPlansDto {
        /// Every live task.
        pub total: u32,
        pub enabled: u32,
        /// Copying or restoring now.
        pub busy: u32,
        /// The last copy failed.
        pub failed: u32,
        pub warnings: u32,
        /// Their server is offline.
        pub offline: u32,
    }
);

ipc_struct!(
    /// A copy in progress (its phase and progress come with `run://progress`).
    pub struct TrayRunDto {
        pub run_id: String,
        pub plan_id: String,
        pub plan_name: String,
        pub server_id: String,
        pub server_name: String,
        pub kind: SourceKindDto,
        pub identity: IdentityDto,
    }
);

ipc_struct!(
    /// A restore in progress (its items advance with `restore://progress`).
    pub struct TrayRestoreDto {
        pub restore_id: String,
        /// Servers it writes into (empty: only folders of this computer).
        pub server_names: Vec<String>,
        pub items: u32,
    }
);

ipc_struct!(
    /// One of the next scheduled copies.
    pub struct TrayNextRunDto {
        pub plan_id: String,
        pub plan_name: String,
        pub server_name: String,
        pub at: String,
        pub identity: IdentityDto,
    }
);

ipc_struct!(
    /// The repository volume of this computer (*Este Mac*).
    pub struct TrayDiskDto {
        pub mounted: bool,
        pub free_bytes: u64,
        pub total_bytes: u64,
    }
);

ipc_struct!(
    /// Output of `GetTrayStatus`: everything the quick panel and the tray icon show.
    pub struct TrayStatusDto {
        pub plans: TrayPlansDto,
        /// Copies in progress, oldest first.
        pub runs: Vec<TrayRunDto>,
        pub restores: Vec<TrayRestoreDto>,
        /// The counts of the notification centre (icon: warning or critical).
        pub alerts: AlertSummaryDto,
        /// The newest open alerts (at most [`super::queries::GetTrayStatus::LATEST_ALERTS`]).
        pub latest_alerts: Vec<AlertDto>,
        /// The next scheduled copies (at most [`super::queries::GetTrayStatus::NEXT_RUNS`]).
        pub next_runs: Vec<TrayNextRunDto>,
        pub pause: Option<SchedulePauseDto>,
        pub disk: TrayDiskDto,
    }
);
