//! Query outputs and command inputs of the restore drills.

/// A finished drill (`ListDrills`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DrillDto {
    pub id: String,
    pub version_id: String,
    pub plan_id: String,
    pub plan_name: String,
    pub server_name: String,
    /// `scheduled` or `manual`.
    pub trigger: String,
    /// `sqlite`, `testServer`, `fileSample` or `archive`.
    pub method: String,
    /// `passed`, `failed` or `skipped`.
    pub outcome: String,
    /// The failure (a sentence) or the skip reason (`destinationLocked`,
    /// `insufficientSpace`, `versionUnavailable`).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub reason: Option<String>,
    pub checked: u64,
    pub total: u64,
    /// Only the archive was checked: "comprobación reducida".
    pub reduced: bool,
    pub findings: Vec<String>,
    pub started_at: String,
    pub finished_at: String,
    pub duration_ms: u64,
}

/// The last drill of a version, on its row of the Registro ("Restauración probada hace 3
/// días ✓") and on the timeline of the resource panel.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VersionDrillDto {
    pub drill_id: String,
    /// `passed`, `failed` or `skipped`.
    pub outcome: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub reason: Option<String>,
    pub method: String,
    pub reduced: bool,
    pub checked: u64,
    pub total: u64,
    pub finished_at: String,
}

/// The cadence of a task: `inherit`, `off` or `every` (with `everyDays`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PlanCadenceDto {
    pub mode: CadenceModeDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub every_days: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum CadenceModeDto {
    Inherit,
    Off,
    Every,
}

/// The test server of a task: `inherit`, `none` or `server` (with `serverId`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TestServerChoiceDto {
    pub mode: TestServerModeDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub server_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum TestServerModeDto {
    Inherit,
    None,
    Server,
}

/// One task in Ajustes → Prueba de restauración.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PlanDrillDto {
    pub plan_id: String,
    pub plan_name: String,
    pub server_id: String,
    pub server_name: String,
    /// `database` or `files`.
    pub kind: String,
    pub cadence: PlanCadenceDto,
    pub test_server: TestServerChoiceDto,
    /// The cadence that applies (`None`: off).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub effective_every_days: Option<u16>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub last_drill_at: Option<String>,
    /// When its next scheduled drill is due (it runs in the next quiet hours after it).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub next_due_at: Option<String>,
}

/// A server that can be a test server (it has a MySQL/MariaDB or PostgreSQL access).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TestServerCandidateDto {
    pub server_id: String,
    pub name: String,
    /// `mysql` and/or `postgres`.
    pub engines: Vec<String>,
}

/// `GetDrillSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DrillSettingsDto {
    pub enabled: bool,
    pub every_days: u16,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub test_server_id: Option<String>,
    /// The quiet hours of the verification, where the scheduled drills run.
    pub window_start_hour: u8,
    pub window_end_hour: u8,
    pub plans: Vec<PlanDrillDto>,
    pub test_servers: Vec<TestServerCandidateDto>,
}

/// The drill running now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ActiveDrillDto {
    pub drill_id: String,
    pub version_id: String,
    pub plan_id: String,
    /// `scheduled` or `manual`.
    pub trigger: String,
    /// `queued`, `waiting` (a copy writes to its destination), `fetching`, `restoring`,
    /// `checking` or `cleanup`.
    pub phase: String,
    pub done: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub total: Option<u64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub started_at: Option<String>,
}

/// `GetDrillStatus`: the drill running and the ones waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DrillStatusDto {
    pub drills: Vec<ActiveDrillDto>,
}
