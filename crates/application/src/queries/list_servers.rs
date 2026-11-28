//! `ListServers`: the Servers screen.

use std::sync::Arc;

use async_trait::async_trait;

use super::groups::GroupFilter;
use super::nodes::server_summary;
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::ServerSummaryDto;
use crate::error::AppError;
use crate::ports::SchematicReader;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListServers {
    /// Only the servers of this group (`"ungrouped"`: without a group).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub group_id: Option<String>,
}

impl Query for ListServers {
    type Output = Vec<ServerSummaryDto>;
    const NAME: &'static str = "ListServers";

    fn validate(&self) -> Result<(), AppError> {
        GroupFilter::parse(self.group_id.as_deref()).map(drop)
    }
}

pub struct ListServersHandler {
    reader: Arc<dyn SchematicReader>,
    servers: Arc<dyn crate::ports::ServerRepository>,
}

impl ListServersHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            reader: ctx.schematic.clone(),
            servers: ctx.servers.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListServers> for ListServersHandler {
    async fn handle(&self, query: ListServers) -> Result<Vec<ServerSummaryDto>, AppError> {
        let group = GroupFilter::parse(query.group_id.as_deref())?;
        // One read for every access configuration (instead of one `GetServer` per server).
        let details: std::collections::HashMap<_, Vec<_>> = self
            .servers
            .list()
            .await?
            .iter()
            .map(|s| {
                let accesses = s
                    .accesses()
                    .iter()
                    .map(|a| super::get_server::access_detail(s, a));
                (s.id(), accesses.collect())
            })
            .collect();
        let mut servers: Vec<_> = self
            .reader
            .servers()
            .await?
            .iter()
            .filter(|row| group.is_none_or(|g| g.matches(row.group_id)))
            .map(|row| ServerSummaryDto {
                access_details: details.get(&row.id).cloned(),
                ..server_summary(row)
            })
            .collect();
        servers.sort_by_key(|s| s.name.to_lowercase());
        Ok(servers)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::ServerHealth;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::Health;
    use crate::testing::{TestEnv, server_row};

    #[test]
    fn lists_servers_by_name() {
        let env = TestEnv::new();
        let mut b = server_row("web-01", ServerHealth::Offline);
        b.plan_count = 2;
        env.reader
            .set(vec![b, server_row("crm-db", ServerHealth::Online)], vec![]);
        let list = block_on(env.queries().ask(ListServers::default())).unwrap();
        assert_eq!(list[0].name, "crm-db");
        assert_eq!(list[1].health, Health::Offline);
        assert_eq!(list[1].plan_count, 2);
    }

    #[test]
    fn filters_by_group() {
        let env = TestEnv::new();
        let group = arka_domain::shared::ServerGroupId::new();
        let mut web = server_row("web-01", ServerHealth::Online);
        web.group_id = Some(group);
        env.reader.set(
            vec![web, server_row("crm-db", ServerHealth::Online)],
            vec![],
        );
        let only = block_on(env.queries().ask(ListServers {
            group_id: Some(group.to_string()),
        }))
        .unwrap();
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].group_id, Some(group.to_string()));
        let loose = block_on(env.queries().ask(ListServers {
            group_id: Some("ungrouped".into()),
        }))
        .unwrap();
        assert_eq!(loose[0].name, "crm-db");
    }

    #[test]
    fn servers_carry_their_access_configuration() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![crate::testing::mysql_access()]);
        let mut row = server_row("web-01", ServerHealth::Online);
        row.id = server.id();
        env.reader.set(vec![row], vec![]);
        let all = block_on(env.queries().ask(ListServers::default())).unwrap();
        let details = all[0].access_details.as_ref().expect("access details");
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].user.as_deref(), Some("backup"));
    }
}
