//! `GetContainerMetricsHistory`: the aggregated history of a container (SDD §10.5): 24 h of
//! 1-minute points, or 7 / 30 days of 1-hour points. By container **name**: the history
//! survives recreations.

use std::sync::Arc;

use arka_domain::containers::ContainerName;
use arka_domain::shared::ServerId;
use arka_time::SignedDuration;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{
    HistoryResolutionDto, MetricsHistoryDto, MetricsHistoryRangeDto, MetricsPointDto,
};
use crate::containers::ports::{HistoryResolution, MetricsHistoryReader};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::Clock;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetContainerMetricsHistory {
    pub server_id: String,
    pub container_name: String,
    pub range: MetricsHistoryRangeDto,
}

impl Query for GetContainerMetricsHistory {
    type Output = MetricsHistoryDto;
    const NAME: &'static str = "GetContainerMetricsHistory";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        ContainerName::new(&self.container_name)?;
        Ok(())
    }
}

/// The resolution and the length of a range.
#[must_use]
pub const fn window(range: MetricsHistoryRangeDto) -> (HistoryResolution, SignedDuration) {
    match range {
        MetricsHistoryRangeDto::Day => (HistoryResolution::Minute, SignedDuration::from_hours(24)),
        MetricsHistoryRangeDto::Week => (HistoryResolution::Hour, SignedDuration::from_hours(168)),
        MetricsHistoryRangeDto::Month => (HistoryResolution::Hour, SignedDuration::from_hours(720)),
    }
}

pub struct GetContainerMetricsHistoryHandler {
    history: Arc<dyn MetricsHistoryReader>,
    clock: Arc<dyn Clock>,
}

impl GetContainerMetricsHistoryHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            history: ctx.history.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetContainerMetricsHistory> for GetContainerMetricsHistoryHandler {
    async fn handle(&self, q: GetContainerMetricsHistory) -> Result<MetricsHistoryDto, AppError> {
        let server: ServerId = parse_id(&q.server_id)?;
        let name = ContainerName::new(&q.container_name)?;
        let (resolution, span) = window(q.range);
        let points = self
            .history
            .points(server, name.as_str(), resolution, self.clock.now() - span)
            .await?
            .into_iter()
            .map(|p| MetricsPointDto {
                at: timestamp(p.at),
                samples: p.samples,
                cpu_avg: p.cpu_avg,
                cpu_max: p.cpu_max,
                memory_avg: p.memory_avg,
                memory_max: p.memory_max,
                memory_limit: p.memory_limit,
                net_rx_bps: p.net_rx,
                net_tx_bps: p.net_tx,
                block_read_bps: p.block_read,
                block_write_bps: p.block_write,
            })
            .collect();
        Ok(MetricsHistoryDto {
            range: q.range,
            resolution: match resolution {
                HistoryResolution::Minute => HistoryResolutionDto::Minute,
                HistoryResolution::Hour => HistoryResolutionDto::Hour,
            },
            points,
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_time::Timestamp;
    use futures::executor::block_on;

    use super::*;
    use crate::containers::ports::MetricsPoint;
    use crate::containers::testing::ContainersEnv;

    fn point(at: Timestamp, cpu: f64) -> MetricsPoint {
        MetricsPoint {
            at,
            samples: 30,
            cpu_avg: cpu,
            cpu_max: cpu * 2.0,
            memory_avg: 100.0,
            memory_max: 120.0,
            memory_limit: Some(1024),
            net_rx: 1.0,
            net_tx: 2.0,
            block_read: 3.0,
            block_write: 4.0,
        }
    }

    #[test]
    fn each_range_reads_its_resolution_and_window() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        let now = env.clock.now();
        {
            let mut points = env.history.points.lock().unwrap();
            points.push((
                server,
                "shop-db".into(),
                HistoryResolution::Minute,
                point(now - SignedDuration::from_mins(5), 10.0),
            ));
            points.push((
                server,
                "shop-db".into(),
                HistoryResolution::Minute,
                point(now - SignedDuration::from_hours(30), 99.0),
            ));
            points.push((
                server,
                "shop-db".into(),
                HistoryResolution::Hour,
                point(now - SignedDuration::from_hours(72), 20.0),
            ));
            points.push((
                server,
                "shop-db".into(),
                HistoryResolution::Hour,
                point(now - SignedDuration::from_hours(480), 30.0),
            ));
        }
        let ask = |range| {
            block_on(env.queries().ask(GetContainerMetricsHistory {
                server_id: server.to_string(),
                container_name: "shop-db".into(),
                range,
            }))
            .unwrap()
        };
        let day = ask(MetricsHistoryRangeDto::Day);
        assert_eq!(day.resolution, HistoryResolutionDto::Minute);
        assert_eq!(day.points.len(), 1);
        assert!((day.points[0].cpu_avg - 10.0).abs() < 1e-9);
        assert_eq!(ask(MetricsHistoryRangeDto::Week).points.len(), 1);
        let month = ask(MetricsHistoryRangeDto::Month);
        assert_eq!(month.resolution, HistoryResolutionDto::Hour);
        assert_eq!(month.points.len(), 2);
        assert_eq!(month.points[0].memory_limit, Some(1024));
    }
}
