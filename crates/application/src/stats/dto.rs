//! What the charts show (SDD §9.3, §15).

/// The window of a chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum StatsRangeDto {
    #[default]
    Days30,
    Days90,
    Year,
}

impl StatsRangeDto {
    #[must_use]
    pub const fn days(self) -> i64 {
        match self {
            Self::Days30 => 30,
            Self::Days90 => 90,
            Self::Year => 365,
        }
    }
}

macro_rules! ipc_struct {
    ($(#[$meta:meta])* pub struct $name:ident { $($body:tt)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub struct $name { $($body)* }
    };
}

ipc_struct! {
    /// Time spent in a phase (`extracting`, `compressing`…).
    pub struct PhaseDurationDto {
        pub phase: String,
        pub ms: u64,
    }
}

ipc_struct! {
    /// One finished run of a task.
    pub struct PlanRunPointDto {
        pub run_id: String,
        pub finished_at: String,
        /// `succeeded`, `failed` or `cancelled`.
        pub outcome: String,
        /// `manual`, `scheduled` or `retry`.
        pub trigger: String,
        pub duration_ms: u64,
        pub phases: Vec<PhaseDurationDto>,
        pub original_bytes: Option<u64>,
        pub stored_bytes: Option<u64>,
        /// Original bytes per second of reading and compressing (`None` without a version).
        pub throughput_bps: Option<u64>,
        pub warnings: u32,
    }
}

ipc_struct! {
    /// The numbers above the charts of a task.
    pub struct PlanStatsSummaryDto {
        pub runs: u32,
        pub succeeded: u32,
        pub failed: u32,
        pub cancelled: u32,
        /// Succeeded of the runs that ended (cancelled ones do not count); `None` without runs.
        pub success_percent: Option<u32>,
        pub avg_duration_ms: Option<u64>,
        pub avg_throughput_bps: Option<u64>,
        /// The last version: its sizes and what compression saved.
        pub last_original_bytes: Option<u64>,
        pub last_stored_bytes: Option<u64>,
        pub savings_percent: Option<u32>,
        /// Average time per phase of the successful runs.
        pub phase_avg_ms: Vec<PhaseDurationDto>,
    }
}

ipc_struct! {
    /// `GetPlanStats`: the history of a task in a window.
    pub struct PlanStatsDto {
        pub plan_id: String,
        pub range: StatsRangeDto,
        pub from: String,
        pub to: String,
        /// Oldest first.
        pub runs: Vec<PlanRunPointDto>,
        pub summary: PlanStatsSummaryDto,
    }
}

ipc_struct! {
    /// What a destination kept at the end of a day.
    pub struct GrowthPointDto {
        /// `YYYY-MM-DD` (UTC).
        pub day: String,
        pub bytes: u64,
        pub versions: u32,
    }
}

ipc_struct! {
    /// What a task of a server keeps in a destination now (the sunburst of space).
    pub struct StorageSliceDto {
        pub server_id: String,
        pub plan_id: String,
        pub bytes: u64,
        pub versions: u32,
    }
}

ipc_struct! {
    /// `GetStorageGrowth`: what Arka keeps in a destination, day by day, and when it fills up
    /// at the current pace (SDD §10.9).
    pub struct StorageGrowthDto {
        pub destination_id: String,
        pub range: StatsRangeDto,
        pub from: String,
        pub to: String,
        /// One per day, oldest first.
        pub points: Vec<GrowthPointDto>,
        pub used_bytes: u64,
        pub versions: u32,
        /// The last measure of the destination (`None`: never measured or not measurable).
        pub free_bytes: Option<u64>,
        pub total_bytes: Option<u64>,
        /// Bytes added per day at the current pace (negative: it shrinks; `None`: too little
        /// history).
        pub bytes_per_day: Option<i64>,
        /// Days until it is full at that pace (`None`: it does not grow or not within 5 years).
        pub days_until_full: Option<u32>,
        pub full_at: Option<String>,
        /// What each task keeps there now, biggest first.
        pub breakdown: Vec<StorageSliceDto>,
    }
}
