//! `GetSpaceOverview(subject?)`: the space of every server and of this computer (and, from
//! wave 2B, of every destination): measured paths, level, whether the next copy fits, the
//! date of the measure or why it is not available (SDD §9.3, §14.3).

use std::collections::BTreeMap;

use arka_domain::ops::{SpaceSubject, SpaceWatch, WatchedPath};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::space::SpaceContext;
use crate::space::dto::{LowSpacePolicyDto, SpaceOverviewDto, SpaceSubjectRefDto};
use crate::space::ports::SpacePathRow;
use crate::space::support::subject_dto;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetSpaceOverview {
    /// `None`: every subject.
    pub subject: Option<SpaceSubjectRefDto>,
}

impl Query for GetSpaceOverview {
    type Output = SpaceOverviewDto;
    const NAME: &'static str = "GetSpaceOverview";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(s) = &self.subject {
            s.parse()?;
        }
        Ok(())
    }
}

pub struct GetSpaceOverviewHandler {
    ctx: SpaceContext,
}

impl GetSpaceOverviewHandler {
    #[must_use]
    pub fn new(ctx: &SpaceContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

fn watched(row: SpacePathRow) -> WatchedPath {
    WatchedPath {
        path: row.path,
        level: row.level,
        reading: row.reading,
        unavailable: row.unavailable,
        shortfall: row.shortfall,
        measured_at: row.measured_at,
    }
}

#[async_trait]
impl QueryHandler<GetSpaceOverview> for GetSpaceOverviewHandler {
    async fn handle(&self, q: GetSpaceOverview) -> Result<SpaceOverviewDto, AppError> {
        let only = q
            .subject
            .as_ref()
            .map(SpaceSubjectRefDto::parse)
            .transpose()?;
        let global = self.ctx.settings.get().await?.space;
        let watches: BTreeMap<SpaceSubject, SpaceWatch> = self
            .ctx
            .watches
            .list()
            .await?
            .into_iter()
            .map(|w| (w.subject(), w))
            .collect();
        let mut rows: BTreeMap<SpaceSubject, (Vec<WatchedPath>, Option<DateTime<Utc>>)> =
            BTreeMap::new();
        for row in self.ctx.reader.paths(only).await? {
            let entry = rows.entry(row.subject).or_default();
            entry.1 = entry.1.max(Some(row.observed_at));
            entry.0.push(watched(row));
        }
        // Every server is listed (never measured: unknown), then this computer.
        let mut subjects: Vec<(SpaceSubject, Option<String>)> = self
            .ctx
            .schematic
            .servers()
            .await?
            .into_iter()
            .map(|s| (SpaceSubject::Server(s.id), Some(s.name)))
            .collect();
        subjects.push((SpaceSubject::ThisMac, None));
        for subject in rows.keys() {
            if !subjects.iter().any(|(s, _)| s == subject) {
                subjects.push((*subject, None));
            }
        }
        let subjects = subjects
            .into_iter()
            .filter(|(s, _)| only.is_none_or(|o| o == *s))
            .map(|(subject, name)| {
                let watch = watches.get(&subject);
                let (paths, observed_at) = rows.get(&subject).cloned().unwrap_or_default();
                // A disabled watch shows nothing measured (its paths were forgotten).
                let paths = if watch.is_some_and(|w| !w.enabled()) {
                    Vec::new()
                } else {
                    paths
                };
                subject_dto(subject, name, watch, &paths, observed_at, &global)
            })
            .collect();
        Ok(SpaceOverviewDto {
            defaults: LowSpacePolicyDto::from(global),
            subjects,
        })
    }
}
