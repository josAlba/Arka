//! `ListPlans`: the Tasks screen.

use std::collections::HashMap;
use std::sync::Arc;

use arka_domain::shared::ServerId;
use async_trait::async_trait;

use super::groups::GroupFilter;
use super::nodes::plan_summary;
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::dto::PlanSummaryDto;
use crate::error::AppError;
use crate::ports::{Clock, SchematicReader};
use crate::support::parse_id;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListPlans {
    /// Only the plans of this server.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub server_id: Option<String>,
    /// Only the plans of the servers of this group (`"ungrouped"`: without a group).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub group_id: Option<String>,
}

impl Query for ListPlans {
    type Output = Vec<PlanSummaryDto>;
    const NAME: &'static str = "ListPlans";

    fn validate(&self) -> Result<(), AppError> {
        self.server_id
            .as_deref()
            .map(parse_id::<ServerId>)
            .transpose()?;
        GroupFilter::parse(self.group_id.as_deref()).map(drop)
    }
}

pub struct ListPlansHandler {
    reader: Arc<dyn SchematicReader>,
    plans: Arc<dyn crate::ports::PlanRepository>,
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn FireCalendar>,
}

impl ListPlansHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            reader: ctx.schematic.clone(),
            plans: ctx.plans.clone(),
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListPlans> for ListPlansHandler {
    async fn handle(&self, query: ListPlans) -> Result<Vec<PlanSummaryDto>, AppError> {
        let only: Option<ServerId> = query.server_id.as_deref().map(parse_id).transpose()?;
        let group = GroupFilter::parse(query.group_id.as_deref())?;
        let now = self.clock.now();
        let servers: HashMap<_, _> = self
            .reader
            .servers()
            .await?
            .into_iter()
            .map(|s| (s.id, s))
            .collect();
        // One read for every definition (instead of one `GetPlan` per task in the UI).
        let definitions: HashMap<_, _> = self
            .plans
            .list()
            .await?
            .iter()
            .map(|p| (p.id(), super::get_plan::plan_definition(p)))
            .collect();
        let mut plans: Vec<_> = self
            .reader
            .resources()
            .await?
            .iter()
            .filter(|r| only.is_none_or(|id| r.server_id == id))
            .filter(|r| {
                group.is_none_or(|g| g.matches(servers.get(&r.server_id).and_then(|s| s.group_id)))
            })
            .map(|r| PlanSummaryDto {
                definition: definitions.get(&r.plan_id).cloned(),
                ..plan_summary(r, servers.get(&r.server_id), &*self.calendar, now)
            })
            .collect();
        plans.sort_by(|a, b| (&a.server_name, &a.name).cmp(&(&b.server_name, &b.name)));
        Ok(plans)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::ServerHealth;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::LineState;
    use crate::testing::{TestEnv, resource_row, server_row};

    #[test]
    fn lists_sorted_and_filtered_by_server() {
        let env = TestEnv::new();
        let web = server_row("web-01", ServerHealth::Online);
        let crm = server_row("crm-db", ServerHealth::Online);
        let mut disabled = resource_row(&web, "shop");
        disabled.enabled = false;
        env.reader.set(
            vec![web.clone(), crm.clone()],
            vec![
                disabled,
                resource_row(&crm, "crm"),
                resource_row(&web, "/var/www"),
            ],
        );
        let all = block_on(env.queries().ask(ListPlans::default())).unwrap();
        let names: Vec<_> = all
            .iter()
            .map(|p| (p.server_name.as_str(), p.name.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("crm-db", "crm"),
                ("web-01", "/var/www"),
                ("web-01", "shop")
            ]
        );
        assert_eq!(all[2].line_state, LineState::Disabled);
        assert_eq!(all[2].retention_label, "Últimas 7 copias");
        let only = block_on(env.queries().ask(ListPlans {
            server_id: Some(crm.id.to_string()),
            group_id: None,
        }))
        .unwrap();
        assert_eq!(only.len(), 1);
    }

    #[test]
    fn filters_by_group() {
        let env = TestEnv::new();
        let group = arka_domain::shared::ServerGroupId::new();
        let mut web = server_row("web-01", ServerHealth::Online);
        web.group_id = Some(group);
        let crm = server_row("crm-db", ServerHealth::Online);
        env.reader.set(
            vec![web.clone(), crm.clone()],
            vec![resource_row(&web, "shop"), resource_row(&crm, "crm")],
        );
        let ask = |g: &str| {
            block_on(env.queries().ask(ListPlans {
                server_id: None,
                group_id: Some(g.to_owned()),
            }))
            .unwrap()
        };
        let grouped = ask(&group.to_string());
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].name, "shop");
        assert_eq!(grouped[0].server_group_id, Some(group.to_string()));
        let loose = ask("ungrouped");
        assert_eq!(loose.len(), 1);
        assert_eq!(loose[0].name, "crm");
    }

    #[test]
    fn plans_carry_their_definition() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![crate::testing::mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let row = server_row("web-01", ServerHealth::Online);
        let mut resource = resource_row(&row, "shop");
        resource.plan_id = plan.id();
        env.reader.set(vec![row], vec![resource]);
        let all = block_on(env.queries().ask(ListPlans::default())).unwrap();
        let definition = all[0].definition.as_ref().expect("definition");
        assert_eq!(definition.id, plan.id().to_string());
        assert_eq!(definition.repo_subdir, plan.repo_subdir().as_str());
    }
}
