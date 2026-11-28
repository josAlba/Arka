//! `SearchFiles`: in which versions a file appears and with which fingerprint ("¿cuándo
//! cambió `config.php`?", SDD §12.3).
//!
//! Only the sidecar indexes are read (never a zip), one version at a time, newest first, and
//! the search stops at `limit` matches. Versions without a sidecar are counted apart.

use std::collections::BTreeMap;
use std::sync::Arc;

use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{PlanId, ServerId};
use async_trait::async_trait;

use super::index_support::{status_dto, time};
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{
    SearchFilesDto, SearchGroupDto, SearchMatchDto, SearchTimelineDto, SearchTimelinePointDto,
    VersionStatusDto,
};
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{CatalogReader, FilePattern, PageRequest, VersionFilter, VersionIndexReader};
use crate::support::{parse_id, parse_time};

/// Matches returned when the query does not say.
pub const DEFAULT_SEARCH_LIMIT: u32 = 200;
/// Upper bound of `limit`.
pub const MAX_SEARCH_LIMIT: u32 = 2000;
/// Paths with a timeline in the answer.
const TIMELINES: usize = 20;
/// Versions read from the registry per page.
const VERSIONS_PAGE: u32 = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase", default)
)]
pub struct SearchFiles {
    /// Text contained in the path (case-insensitive). Either this or `glob`.
    pub query: Option<String>,
    /// Glob over the relative path (`**/config.php`, `*.sql`).
    pub glob: Option<String>,
    pub plan_id: Option<String>,
    pub server_id: Option<String>,
    /// RFC 3339: versions created from / until.
    pub from: Option<String>,
    pub to: Option<String>,
    /// Maximum matches (default 200, at most 2000).
    pub limit: Option<u32>,
}

impl SearchFiles {
    fn pattern(&self) -> Result<FilePattern, AppError> {
        let clean = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        match (clean(&self.query), clean(&self.glob)) {
            (Some(q), None) => Ok(FilePattern::Contains(q)),
            (None, Some(g)) => Ok(FilePattern::Glob(g)),
            _ => Err(arka_domain::DomainError::InvalidValue {
                field: "query",
                reason: "give either a text or a glob".into(),
            }
            .into()),
        }
    }

    fn filter(&self) -> Result<VersionFilter, AppError> {
        Ok(VersionFilter {
            plan_id: self
                .plan_id
                .as_deref()
                .map(parse_id::<PlanId>)
                .transpose()?,
            server_id: self
                .server_id
                .as_deref()
                .map(parse_id::<ServerId>)
                .transpose()?,
            statuses: vec![VersionStatusDto::Available],
            from: parse_time("from", self.from.as_deref())?,
            to: parse_time("to", self.to.as_deref())?,
            ..VersionFilter::default()
        })
    }
}

impl Query for SearchFiles {
    type Output = SearchFilesDto;
    const NAME: &'static str = "SearchFiles";

    fn validate(&self) -> Result<(), AppError> {
        self.pattern()?;
        self.filter().map(drop)
    }
}

pub struct SearchFilesHandler {
    catalog: Arc<dyn CatalogReader>,
    index: Arc<dyn VersionIndexReader>,
}

impl SearchFilesHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            catalog: ctx.catalog.clone(),
            index: restore.index.clone(),
        }
    }
}

/// Marks where the fingerprint of each path changed (groups are newest first) and builds the
/// timelines, oldest first.
fn mark_changes(groups: &mut [SearchGroupDto]) -> Vec<SearchTimelineDto> {
    let mut timelines: BTreeMap<String, SearchTimelineDto> = BTreeMap::new();
    for group in groups.iter_mut().rev() {
        for m in &mut group.matches {
            let line = timelines
                .entry(m.path.clone())
                .or_insert_with(|| SearchTimelineDto {
                    path: m.path.clone(),
                    points: Vec::new(),
                    changes: 0,
                });
            m.changed = line
                .points
                .last()
                .is_none_or(|prev| prev.sha256 != m.sha256 || prev.size != m.size);
            if m.changed && !line.points.is_empty() {
                line.changes += 1;
            }
            line.points.push(SearchTimelinePointDto {
                version_id: group.version_id.clone(),
                created_at: group.created_at.clone(),
                sha256: m.sha256.clone(),
                size: m.size,
                changed: m.changed,
            });
        }
    }
    let mut lines: Vec<SearchTimelineDto> = timelines.into_values().collect();
    lines.sort_by(|a, b| b.changes.cmp(&a.changes).then_with(|| a.path.cmp(&b.path)));
    lines.truncate(TIMELINES);
    lines
}

#[async_trait]
impl QueryHandler<SearchFiles> for SearchFilesHandler {
    async fn handle(&self, q: SearchFiles) -> Result<SearchFilesDto, AppError> {
        let pattern = q.pattern()?;
        let filter = q.filter()?;
        let limit = q
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT);
        let mut out = SearchFilesDto {
            groups: Vec::new(),
            timelines: Vec::new(),
            total_matches: 0,
            truncated: false,
            versions_scanned: 0,
            versions_without_index: 0,
        };
        let mut page = PageRequest::first(VERSIONS_PAGE);
        'pages: loop {
            let versions = self.catalog.list_versions(&filter, page).await?;
            for v in &versions.items {
                let remaining = u64::from(limit).saturating_sub(out.total_matches);
                if remaining == 0 {
                    out.truncated = true;
                    break 'pages;
                }
                let Ok(path) = RepositoryPath::new(&v.file) else {
                    continue;
                };
                out.versions_scanned += 1;
                let found = match self
                    .index
                    .search(&path, &pattern, u32::try_from(remaining).unwrap_or(limit))
                    .await
                {
                    Ok(found) => found,
                    Err(e) => {
                        tracing::warn!(version_id = %v.id, error = %e, "index not searched");
                        None
                    }
                };
                let Some(found) = found else {
                    out.versions_without_index += 1;
                    continue;
                };
                if found.is_empty() {
                    continue;
                }
                out.total_matches += found.len() as u64;
                out.groups.push(SearchGroupDto {
                    version_id: v.id.clone(),
                    plan_id: v.plan_id.clone(),
                    plan_name: v.plan_name.clone(),
                    server_name: v.server_name.clone(),
                    created_at: v.created_at.clone(),
                    matches: found
                        .iter()
                        .map(|f| SearchMatchDto {
                            path: f.path.clone(),
                            size: f.size,
                            sha256: f.sha256.clone(),
                            mtime: time(f.mtime),
                            status: status_dto(f.status),
                            changed: false,
                        })
                        .collect(),
                });
            }
            let seen = u64::from(page.page + 1) * u64::from(page.page_size);
            if versions.items.is_empty() || seen >= versions.total {
                break;
            }
            page.page += 1;
        }
        if out.total_matches >= u64::from(limit) {
            out.truncated = true;
        }
        out.timelines = mark_changes(&mut out.groups);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str, matches: &[(&str, &str)]) -> SearchGroupDto {
        SearchGroupDto {
            version_id: id.into(),
            plan_id: "p".into(),
            plan_name: "web".into(),
            server_name: "web-01".into(),
            created_at: format!("2026-11-2{id}T03:00:00Z"),
            matches: matches
                .iter()
                .map(|(path, sha)| SearchMatchDto {
                    path: (*path).into(),
                    size: 1,
                    sha256: Some((*sha).into()),
                    mtime: None,
                    status: crate::dto::IndexFileStatusDto::Stored,
                    changed: false,
                })
                .collect(),
        }
    }

    #[test]
    fn changes_are_marked_from_the_oldest_version() {
        // Newest first: 3, 2, 1.
        let mut groups = vec![
            group("3", &[("config.php", "b")]),
            group("2", &[("config.php", "a")]),
            group("1", &[("config.php", "a"), ("old.txt", "x")]),
        ];
        let lines = mark_changes(&mut groups);
        assert!(groups[2].matches[0].changed, "first appearance");
        assert!(!groups[1].matches[0].changed, "same fingerprint");
        assert!(groups[0].matches[0].changed, "new fingerprint");
        assert_eq!(lines[0].path, "config.php");
        assert_eq!(lines[0].changes, 1);
        assert_eq!(lines[0].points.len(), 3);
        assert_eq!(lines[0].points[0].version_id, "1");
    }

    #[test]
    fn a_text_or_a_glob_is_required() {
        assert!(SearchFiles::default().validate().is_err());
        let both = SearchFiles {
            query: Some("a".into()),
            glob: Some("*.php".into()),
            ..SearchFiles::default()
        };
        assert!(both.validate().is_err());
        let ok = SearchFiles {
            glob: Some("**/config.php".into()),
            ..SearchFiles::default()
        };
        assert_eq!(
            ok.pattern().unwrap(),
            FilePattern::Glob("**/config.php".into())
        );
    }
}
