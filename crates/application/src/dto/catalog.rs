//! Registry of copies and activity (the contract of `ui/src/lib/contracts.ts`).

use super::{
    ActivityCategory, ActivityLevel, SourceKindDto, TriggerDto, VersionFormatDto, VersionStatusDto,
};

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
    /// Zip or incremental (ADR-013).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub format: VersionFormatDto,
    /// What an incremental version read, reused and added (absent for a zip).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub dedup: Option<DedupStatsDto>,
}

/// The statistics of an incremental version (`DedupStats`, SDD §6.5): the badge of the
/// registry ("incremental · 120 MB nuevos de 4,2 GB") and the section of its report.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DedupStatsDto {
    /// What its files take without deduplicating (= `originalSize`).
    pub logical_bytes: u64,
    /// New chunks, uncompressed.
    pub new_raw_bytes: u64,
    /// What it added to its primary destination (packs and tree; = `storedSize`).
    pub new_stored_bytes: u64,
    /// Files reused from the previous tree, or chunks that were already there.
    pub reused_bytes: u64,
    pub files_read: u64,
    pub files_reused: u64,
    pub chunks_total: u64,
    pub chunks_new: u64,
    /// The epoch of the deduplication key (16 hexadecimal characters).
    pub key_id: String,
    /// It read every file (no previous tree was used).
    pub full_read: bool,
}

impl From<&arka_domain::catalog::DedupStats> for DedupStatsDto {
    fn from(s: &arka_domain::catalog::DedupStats) -> Self {
        let p = s.parts();
        Self {
            logical_bytes: p.logical_bytes.bytes(),
            new_raw_bytes: p.new_raw_bytes.bytes(),
            new_stored_bytes: p.new_stored_bytes.bytes(),
            reused_bytes: p.reused_bytes.bytes(),
            files_read: p.files_read,
            files_reused: p.files_reused,
            chunks_total: p.chunks_total,
            chunks_new: p.chunks_new,
            key_id: p.key.to_hex(),
            full_read: p.parent.is_none(),
        }
    }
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

/// Position in the activity log for keyset pagination: the `(ts, id)` of the last row seen.
/// It is opaque for the UI (it only echoes it back on the next page).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ActivityCursor {
    /// RFC 3339 timestamp with the same precision as [`ActivityDto::ts`].
    pub ts: String,
    pub id: u64,
}

/// One page of the activity log (newest first) and where to continue from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ActivityPage {
    pub items: Vec<ActivityDto>,
    /// Whether more rows follow the last item of this page.
    pub has_more: bool,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub next_cursor: Option<ActivityCursor>,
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
