//! `ListServerGroups`: the groups with their order, colour, number of servers and tasks,
//! aggregated state and space used on this Mac (SDD §9.3).

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;

use super::groups::group_summaries;
use super::nodes::resource_node;
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::dto::ServerGroupDto;
use crate::error::AppError;
use crate::ports::{Clock, SchematicReader};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListServerGroups;

impl Query for ListServerGroups {
    type Output = Vec<ServerGroupDto>;
    const NAME: &'static str = "ListServerGroups";
}

pub struct ListServerGroupsHandler {
    reader: Arc<dyn SchematicReader>,
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn FireCalendar>,
}

impl ListServerGroupsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            reader: ctx.schematic.clone(),
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListServerGroups> for ListServerGroupsHandler {
    async fn handle(&self, _: ListServerGroups) -> Result<Vec<ServerGroupDto>, AppError> {
        let now = self.clock.now();
        let groups = self.reader.server_groups().await?;
        let servers = self.reader.servers().await?;
        let by_id: HashMap<_, _> = servers.iter().map(|s| (s.id, s)).collect();
        let resources: Vec<_> = self
            .reader
            .resources()
            .await?
            .iter()
            .map(|r| resource_node(r, by_id.get(&r.server_id).copied(), &*self.calendar, now))
            .collect();
        Ok(group_summaries(&groups, &servers, &resources))
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::execution::RunState;
    use arka_domain::shared::{
        Appearance, ByteSize, IdentityColor, PaletteColor, RunId, ServerGroupId,
    };
    use futures::executor::block_on;

    use super::*;
    use crate::dto::{IdentityColorDto, IdentitySourceDto, LineState, PaletteColorDto};
    use crate::ports::{ActiveRunRow, ServerGroupRow};
    use crate::testing::{TestEnv, resource_row, server_row};
    use arka_domain::inventory::ServerHealth;

    #[test]
    fn aggregates_servers_tasks_state_and_space() {
        let env = TestEnv::new();
        let prod = ServerGroupRow {
            id: ServerGroupId::new(),
            name: "Producción".into(),
            appearance: Appearance::colored(IdentityColor::Palette(PaletteColor::Identity1)),
            position: 0,
        };
        let empty = ServerGroupRow {
            id: ServerGroupId::new(),
            name: "Staging".into(),
            appearance: Appearance::default(),
            position: 1,
        };
        let mut web = server_row("web-01", ServerHealth::Online);
        web.group_id = Some(prod.id);
        let mut api = server_row("api-02", ServerHealth::Online);
        api.group_id = Some(prod.id);
        let loose = server_row("nas", ServerHealth::Online);
        let mut shop = resource_row(&web, "shop");
        shop.active_run = Some(ActiveRunRow {
            run_id: RunId::new(),
            state: RunState::Running,
        });
        shop.stored_bytes = ByteSize::new(100);
        let mut api_db = resource_row(&api, "api");
        api_db.enabled = false;
        api_db.stored_bytes = ByteSize::new(20);
        let media = resource_row(&loose, "/media");
        env.reader
            .set(vec![web, api, loose], vec![shop, api_db, media]);
        env.reader.set_groups(vec![empty.clone(), prod.clone()]);

        let groups = block_on(env.queries().ask(ListServerGroups)).unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "Producción", "by position");
        assert_eq!(
            groups[0].identity.color,
            Some(IdentityColorDto::Palette {
                color: PaletteColorDto::Identity1
            })
        );
        assert_eq!(groups[0].identity.source, IdentitySourceDto::Own);
        assert_eq!(groups[1].identity.source, IdentitySourceDto::Accent);
        assert_eq!(groups[0].server_count, 2);
        assert_eq!(groups[0].plan_count, 2);
        assert_eq!(groups[0].enabled_plan_count, 1);
        assert_eq!(groups[0].copying_count, 1);
        assert_eq!(groups[0].state, LineState::Copying);
        assert_eq!(groups[0].stored_bytes, 120);
        assert_eq!(groups[1].server_count, 0);
        assert_eq!(groups[1].state, LineState::Disabled);
    }
}
