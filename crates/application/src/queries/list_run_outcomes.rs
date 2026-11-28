//! `ListRunOutcomes`: how the runs ended since a date (heatmap of the registry).

use std::sync::Arc;

use arka_domain::shared::{PlanId, ServerId};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::FinishedRunDto;
use crate::error::AppError;
use crate::ports::{CatalogReader, FinishedRunFilter};
use crate::support::{parse_id, parse_time};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListRunOutcomes {
    /// RFC 3339: runs that ended at or after it.
    pub from: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub server_ids: Vec<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub plan_ids: Vec<String>,
}

impl ListRunOutcomes {
    fn parse(&self) -> Result<FinishedRunFilter, AppError> {
        Ok(FinishedRunFilter {
            from: parse_time("from", Some(&self.from))?.ok_or_else(|| {
                AppError::Validation(arka_domain::DomainError::InvalidValue {
                    field: "from",
                    reason: "is required".to_owned(),
                })
            })?,
            server_ids: self
                .server_ids
                .iter()
                .map(|s| parse_id::<ServerId>(s))
                .collect::<Result<_, _>>()?,
            plan_ids: self
                .plan_ids
                .iter()
                .map(|p| parse_id::<PlanId>(p))
                .collect::<Result<_, _>>()?,
        })
    }
}

impl Query for ListRunOutcomes {
    type Output = Vec<FinishedRunDto>;
    const NAME: &'static str = "ListRunOutcomes";

    fn validate(&self) -> Result<(), AppError> {
        self.parse().map(drop)
    }
}

pub struct ListRunOutcomesHandler {
    catalog: Arc<dyn CatalogReader>,
}

impl ListRunOutcomesHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            catalog: ctx.catalog.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListRunOutcomes> for ListRunOutcomesHandler {
    async fn handle(&self, query: ListRunOutcomes) -> Result<Vec<FinishedRunDto>, AppError> {
        Ok(self.catalog.finished_runs(&query.parse()?).await?)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::shared::RunId;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::FinishedOutcomeDto;
    use crate::testing::TestEnv;

    fn run(plan: PlanId, ended_at: &str, outcome: FinishedOutcomeDto) -> FinishedRunDto {
        FinishedRunDto {
            run_id: RunId::new().to_string(),
            plan_id: plan.to_string(),
            server_id: ServerId::new().to_string(),
            started_at: None,
            ended_at: ended_at.into(),
            duration_ms: 0,
            outcome,
            error: None,
        }
    }

    #[test]
    fn filters_by_date_and_plan() {
        let env = TestEnv::new();
        let (a, b) = (PlanId::new(), PlanId::new());
        env.catalog.set_finished(vec![
            run(a, "2026-09-01T03:15:00Z", FinishedOutcomeDto::Succeeded),
            run(a, "2026-11-20T03:15:00Z", FinishedOutcomeDto::Warnings),
            run(b, "2026-11-21T03:15:00Z", FinishedOutcomeDto::Failed),
        ]);
        let all = block_on(env.queries().ask(ListRunOutcomes {
            from: "2026-11-01T00:00:00Z".into(),
            ..ListRunOutcomes::default()
        }))
        .unwrap();
        assert_eq!(all.len(), 2);
        let only_a = block_on(env.queries().ask(ListRunOutcomes {
            from: "2026-11-01T00:00:00Z".into(),
            server_ids: vec![],
            plan_ids: vec![a.to_string()],
        }))
        .unwrap();
        assert_eq!(only_a.len(), 1);
        assert_eq!(only_a[0].outcome, FinishedOutcomeDto::Warnings);
        let bad = block_on(env.queries().ask(ListRunOutcomes::default()));
        assert_eq!(bad.unwrap_err().code(), "validation");
    }
}
