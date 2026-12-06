//! `GetPlanStats` and `GetStorageGrowth` (SDD §9.3).

use std::sync::Arc;

use arka_domain::ops::space::SpaceSubject;
use arka_domain::shared::{DestinationId, PlanId};
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_time::SignedDuration;
use async_trait::async_trait;

use super::StatsContext;
use super::dto::{PlanStatsDto, StatsRangeDto, StorageGrowthDto};
use super::ports::StatsReader;
use super::series;
use crate::bus::{Query, QueryHandler};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::Clock;
use crate::space::ports::SpaceReader;
use crate::support::parse_id;

/// The runs of a task in a window: points of the charts and their summary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetPlanStats {
    pub plan_id: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub range: StatsRangeDto,
}

impl Query for GetPlanStats {
    type Output = PlanStatsDto;
    const NAME: &'static str = "GetPlanStats";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(|_| ())
    }
}

pub struct GetPlanStatsHandler {
    reader: Arc<dyn StatsReader>,
    clock: Arc<dyn Clock>,
}

impl GetPlanStatsHandler {
    #[must_use]
    pub fn new(stats: &StatsContext) -> Self {
        Self {
            reader: stats.reader.clone(),
            clock: stats.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetPlanStats> for GetPlanStatsHandler {
    async fn handle(&self, query: GetPlanStats) -> Result<PlanStatsDto, AppError> {
        let plan: PlanId = parse_id(&query.plan_id)?;
        let now = self.clock.now();
        let from = now - SignedDuration::from_hours(24 * (query.range.days()));
        let rows = self.reader.plan_runs(plan, from).await?;
        Ok(PlanStatsDto {
            plan_id: plan.to_string(),
            range: query.range,
            from: timestamp(from),
            to: timestamp(now),
            runs: rows.iter().map(series::point).collect(),
            summary: series::summary(&rows),
        })
    }
}

/// What Arka keeps in a destination (`None`: *Este Mac*), day by day.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetStorageGrowth {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub destination_id: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub range: StatsRangeDto,
}

impl Query for GetStorageGrowth {
    type Output = StorageGrowthDto;
    const NAME: &'static str = "GetStorageGrowth";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(id) = &self.destination_id {
            parse_id::<DestinationId>(id)?;
        }
        Ok(())
    }
}

pub struct GetStorageGrowthHandler {
    reader: Arc<dyn StatsReader>,
    space: Arc<dyn SpaceReader>,
    clock: Arc<dyn Clock>,
}

impl GetStorageGrowthHandler {
    #[must_use]
    pub fn new(stats: &StatsContext) -> Self {
        Self {
            reader: stats.reader.clone(),
            space: stats.space.clone(),
            clock: stats.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetStorageGrowth> for GetStorageGrowthHandler {
    async fn handle(&self, query: GetStorageGrowth) -> Result<StorageGrowthDto, AppError> {
        let destination = match &query.destination_id {
            Some(id) => parse_id::<DestinationId>(id)?,
            None => THIS_MAC_DESTINATION,
        };
        let now = self.clock.now();
        let from = now - SignedDuration::from_hours(24 * (query.range.days() - 1));
        let copies = self.reader.stored_copies(destination, from).await?;
        let points = series::daily(&copies, from, now);
        let (used_bytes, versions) = points.last().map_or((0, 0), |p| (p.bytes, p.versions));
        let subject = if destination == THIS_MAC_DESTINATION {
            SpaceSubject::ThisMac
        } else {
            SpaceSubject::Destination(destination)
        };
        let reading = self
            .space
            .paths(Some(subject))
            .await?
            .into_iter()
            .find_map(|row| row.reading);
        let free_bytes = reading.as_ref().map(|r| r.free().bytes());
        let total_bytes = reading.as_ref().and_then(|r| r.total()).map(|t| t.bytes());
        let forecast = series::forecast(&points, free_bytes);
        let days_until_full = forecast.and_then(|(_, days)| days);
        Ok(StorageGrowthDto {
            destination_id: destination.to_string(),
            range: query.range,
            from: timestamp(from),
            to: timestamp(now),
            used_bytes,
            versions,
            free_bytes,
            total_bytes,
            bytes_per_day: forecast.map(|(pace, _)| pace),
            days_until_full,
            full_at: days_until_full
                .map(|d| timestamp(now + SignedDuration::from_hours(24 * (i64::from(d))))),
            breakdown: series::breakdown(&copies, now),
            points,
        })
    }
}
