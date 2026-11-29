//! Registry of copies and activity (the contract of `ui/src/lib/contracts.ts`).

use super::{ActivityCategory, ActivityLevel, SourceKindDto, TriggerDto, VersionStatusDto};

/// One row of the registry of copies.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VersionDto {
    pub id: String,
    pub plan_id: String,
    /// The run that produced the version (link to the run detail).
    pub run_id: String,
    pub plan_name: String,
    pub server_id: String,
    pub server_name: String,
    pub kind: SourceKindDto,
    pub created_at: String,
    /// Relative to the repository root.
    pub file: String,
    /// Filled by the query handler from the repository root (readers may leave it empty).
    pub absolute_path: String,
    pub original_size: u64,
    pub stored_size: u64,
    pub sha256: String,
    pub duration_ms: u64,
    /// `"42 tablas · 1,8 M filas"` (already formatted, see [`crate::format::contents_label`]).
    pub contents: String,
    pub pinned: bool,
    pub status: VersionStatusDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub deleted_reason: Option<String>,
    pub trigger: TriggerDto,
    pub warnings: u32,
    /// Its copies, one per destination (SDD §8.1: "Este Mac ✓ · Pendrive azul ⏳").
    #[cfg_attr(feature = "ipc", serde(default))]
    pub copies: Vec<crate::storage::dto::VersionCopyDto>,
    /// Its last restore drill (SDD §10.11): "Restauración probada hace 3 días ✓".
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub drill: Option<crate::drill::dto::VersionDrillDto>,
}

/// One entry of the activity log.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ActivityDto {
    pub id: u64,
    pub ts: String,
    pub category: ActivityCategory,
    pub level: ActivityLevel,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub server_id: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub plan_id: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub run_id: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub version_id: Option<String>,
    pub message: String,
}

/// One slice of the resource breakdown (tables of a DB, file types of a tree).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BreakdownItemDto {
    pub label: String,
    pub bytes: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub items: Option<u64>,
}

/// A page of results.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Total matching items (all pages).
    pub total: u64,
    /// 0-based.
    pub page: u32,
    pub page_size: u32,
}

impl<T> Page<T> {
    #[must_use]
    pub const fn empty(page: u32, page_size: u32) -> Self {
        Self {
            items: Vec::new(),
            total: 0,
            page,
            page_size,
        }
    }
}
