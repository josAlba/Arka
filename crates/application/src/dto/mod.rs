//! Outputs of the queries and payloads of the UI events. They reproduce the UI contract
//! (`ui/src/lib/contracts.ts`) field by field; with the `ipc` feature they serialize in
//! `camelCase` and derive `specta::Type`. Ids and dates are strings (UUID / RFC 3339 UTC).
//!
//! Note for the Tauri layer: sizes are `u64`; export with
//! `BigIntExportBehavior::Number` so they become `number` as in the contract.

mod appearance;
mod catalog;
mod enums;
mod events;
mod explorer;
mod groups;
mod index;
mod restore;
mod runs;
mod schematic;
mod screens;

use chrono::{DateTime, SecondsFormat, Utc};

pub use appearance::{
    AppearanceDto, IconRefDto, IdentityColorDto, IdentityDto, IdentitySourceDto, PaletteColorDto,
    UploadedImageDto,
};
pub use catalog::{
    ActivityCursor, ActivityDto, ActivityPage, BreakdownItemDto, DedupStatsDto, Page, VersionDto,
};
pub use enums::{
    AccessKindDto, ActivityCategory, ActivityLevel, DbEngine, EntryKind, Health, LineState,
    MacModel, PreparingStepDto, RunOutcomeDto, RunPhaseDto, RunStateDto, SourceKindDto, TableKind,
    TriggerDto, VersionFormatDto, VersionStatusDto,
};
pub use events::{ReadModelInvalidatedEvent, RepositoryStatusEvent, ServerHealthEvent};
pub use explorer::{
    ColumnKindDto, ExplorerCellDto, ExplorerCellValueDto, ExplorerColumnDto, ExplorerExportDto,
    ExplorerIndexDto, ExplorerLimitsDto, ExplorerObjectDto, ExplorerPreviewDto,
    ExplorerPreviewTableDto, ExplorerProgressDto, ExplorerQueryResultDto, ExplorerQueryStatusDto,
    ExplorerResultColumnDto, ExplorerRowDto, ExplorerRowsDto, ExplorerSessionDto, ExplorerStateDto,
    ExplorerTableDto, ExplorerTableProgressDto, ExplorerTableStateDto, ExplorerVersionDto,
    ExportFormatDto,
};
pub use groups::{GroupRunDto, ServerGroupDto};
pub use index::{
    CompareSideDto, ExportedReportDto, FileChangeDto, FileDiffDto, IndexEntryDto, IndexFileDto,
    IndexFileKindDto, IndexFileStatusDto, ReportHostDto, ReportIgnoreDto, ReportIgnoreFileDto,
    ReportLogLineDto, ReportObjectDto, ReportPhaseDto, ReportPlanDto, ReportServerDto,
    ReportStatusCountDto, ReportSummaryDto, ReportTableDto, ReportTreeDto, ReportWarningDto,
    SearchFilesDto, SearchGroupDto, SearchMatchDto, SearchTimelineDto, SearchTimelinePointDto,
    TableDiffDto, VersionComparisonDto, VersionFilesDto, VersionReportDto,
};
pub use restore::{
    ConflictPolicyDto, DbRestoreModeDto, RestoreDetailDto, RestoreItemDto, RestoreItemPreviewDto,
    RestoreItemStateDto, RestoreLaneDto, RestorePhaseDto, RestorePhaseRecordDto, RestorePlanDto,
    RestorePreviewDto, RestoreProgressDto, RestoreServerDto, RestoreStateDto, RestoreStateEvent,
    RestoreSummaryDto, RestoreTargetDto, RestoreVersionPointDto, SafetyBackupDto,
    VersionContentsDto, VersionEntryDto, VersionTableDto, error_dto,
};
pub use runs::{
    FinishedOutcomeDto, FinishedRunDto, LogLevelDto, PhaseDto, RunDetailDto, RunErrorDto,
    RunLogLineDto, RunProgressDto, RunStateEvent,
};
pub use schematic::{
    LastRunDto, LocalNodeDto, PlanDetailDto, ResourceNodeDto, ResourceTargetDto, SchematicDto,
    ServerNodeDto, SourceVolumeDto, TransitChannelDto, TransitDto, TransitSecurityDto,
};
pub use screens::{
    AccessDetailDto, AccessTestDto, BrowseDto, DatabaseEntryDto, DirEntryDto,
    FileSelectionPreviewDto, IgnoreFileDto, IgnoreWarningDto, IgnoredEntryDto, PlanSummaryDto,
    RetentionPreviewDto, RetentionPreviewItemDto, SchedulePreviewDto, ServerDetailDto,
    ServerSummaryDto, SettingsDto, SftpJumpDetailDto, TableEntryDto, TunnelDetailDto,
};

/// RFC 3339 in UTC with second precision (`2026-11-26T03:15:00Z`), the format of every date
/// in the DTOs.
#[must_use]
pub fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(all(test, feature = "ipc"))]
mod ipc_tests {
    use secrecy::ExposeSecret;

    use super::*;
    use crate::commands::RunPlanNow;
    use crate::commands::inputs::AccessInput;

    #[test]
    fn dtos_serialize_like_the_contract() {
        let node = ServerNodeDto {
            id: "1".into(),
            name: "web-01".into(),
            host: "10.0.0.12".into(),
            health: Health::Online,
            latency_ms: Some(4),
            offline_since: None,
            accesses: vec![AccessKindDto::Mysql, AccessKindDto::Sftp],
            group_id: None,
            identity: IdentityDto::accent(),
        };
        let json = serde_json::to_value(&node).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": "1", "name": "web-01", "host": "10.0.0.12", "health": "online",
                "latencyMs": 4, "accesses": ["mysql", "sftp"],
                "identity": { "hue": 163, "source": "accent" }
            })
        );
        assert_eq!(serde_json::to_value(MacModel::MacMini).unwrap(), "mac-mini");
        assert_eq!(serde_json::to_value(MacModel::Macbook).unwrap(), "macbook");
        assert_eq!(
            serde_json::to_value(MacModel::WindowsPc).unwrap(),
            "windows-pc"
        );
        assert_eq!(
            serde_json::to_value(RunPhaseDto::Compressing).unwrap(),
            "compressing"
        );
        assert_eq!(serde_json::to_value(LineState::Healthy).unwrap(), "healthy");
        assert_eq!(
            serde_json::to_value(IdentityColorDto::Palette {
                color: PaletteColorDto::Identity3
            })
            .unwrap(),
            serde_json::json!({ "kind": "palette", "color": "identity-3" })
        );
        assert_eq!(
            serde_json::to_value(IdentityColorDto::Custom { hue: 212 }).unwrap(),
            serde_json::json!({ "kind": "custom", "hue": 212 })
        );
        assert_eq!(
            serde_json::to_value(IconRefDto::Library {
                key: "store".into()
            })
            .unwrap(),
            serde_json::json!({ "kind": "library", "key": "store" })
        );
    }

    #[test]
    fn inputs_deserialize_with_secrets() {
        let access: AccessInput = serde_json::from_value(serde_json::json!({
            "kind": "sftp", "user": "deploy",
            "auth": { "method": "privateKey", "keyPath": "~/.ssh/id_ed25519", "passphrase": "pp" }
        }))
        .unwrap();
        let AccessInput::Sftp { auth, .. } = access else {
            panic!("sftp expected")
        };
        let crate::commands::inputs::SshAuthInput::PrivateKey { passphrase, .. } = auth else {
            panic!("private key expected")
        };
        assert_eq!(passphrase.unwrap().expose_secret(), "pp");
        let run: RunPlanNow = serde_json::from_value(serde_json::json!({ "planId": "x" })).unwrap();
        assert!(run.trigger.is_none(), "the trigger is not exposed over IPC");
    }
}
