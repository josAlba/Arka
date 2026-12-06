//! `GetSchematic`: the main screen (Mac node, servers and resources with their line state).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;

use super::groups::group_summaries;
use super::nodes::{resource_node, server_node};
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::dto::{LocalNodeDto, SchematicDto};
use crate::error::AppError;
use crate::ports::{
    Clock, DestinationStore, RestoreRepository, SchematicReader, SettingsRepository, SystemInfo,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetSchematic;

impl Query for GetSchematic {
    type Output = SchematicDto;
    const NAME: &'static str = "GetSchematic";
}

pub struct GetSchematicHandler {
    reader: Arc<dyn SchematicReader>,
    destination: Arc<dyn DestinationStore>,
    settings: Arc<dyn SettingsRepository>,
    system: Arc<dyn SystemInfo>,
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn FireCalendar>,
    restores: Arc<dyn RestoreRepository>,
    storage: Option<crate::storage::StorageContext>,
}

impl GetSchematicHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            reader: ctx.schematic.clone(),
            destination: ctx.destination.clone(),
            settings: ctx.settings.clone(),
            system: ctx.system.clone(),
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
            restores: ctx.restores.clone(),
            storage: None,
        }
    }

    /// With the destinations (fourth column) and the targets of each resource.
    #[must_use]
    pub fn with_storage(mut self, storage: crate::storage::StorageContext) -> Self {
        self.storage = Some(storage);
        self
    }

    /// The fourth column. It reads the read models (`rm_destinations`, `rm_space`, the
    /// transfers and the stats); the transit, the targets and the source volume of each
    /// resource come from `rm_resources`, so no aggregate is loaded per request.
    async fn add_storage(
        &self,
        storage: &crate::storage::StorageContext,
    ) -> Result<Vec<crate::storage::dto::DestinationDto>, AppError> {
        crate::storage::queries::list(storage).await
    }
}

#[async_trait]
impl QueryHandler<GetSchematic> for GetSchematicHandler {
    async fn handle(&self, _: GetSchematic) -> Result<SchematicDto, AppError> {
        let now = self.clock.now();
        let servers = self.reader.servers().await?;
        let groups = self.reader.server_groups().await?;
        let resource_rows = self.reader.resources().await?;
        let usage = self.reader.repository_usage().await?;
        let root = self.settings.get().await?.repository_root;
        // The Mac node follows the last measure of `rm_space` (the space watch runs in the
        // background); `statvfs` is only a fallback when there is no measure yet.
        let measure = match &self.storage {
            Some(storage) => storage
                .space
                .paths(Some(arka_domain::ops::SpaceSubject::ThisMac))
                .await
                .ok()
                .and_then(|mut paths| paths.drain(..).next()),
            None => None,
        };
        // An unplugged disk must not break the main screen: it shows "Disco no conectado".
        let fallback = if measure.is_none() {
            self.destination.status().await.ok()
        } else {
            None
        };
        let (repository_path, mounted, total_bytes, free_bytes) = match measure {
            Some(row) => (
                row.path.as_str().to_owned(),
                row.reading.is_some(),
                row.reading
                    .map_or(0, |r| r.total().map_or(0, |t| t.bytes())),
                row.reading.map_or(0, |r| r.free().bytes()),
            ),
            None => fallback.map_or_else(
                || (root.to_string_lossy().into_owned(), false, 0, 0),
                |s| {
                    (
                        s.root.to_string_lossy().into_owned(),
                        s.mounted,
                        s.total.bytes(),
                        s.free.bytes(),
                    )
                },
            ),
        };
        let by_id: HashMap<_, _> = servers.iter().map(|s| (s.id, s)).collect();
        let active_runs = resource_rows
            .iter()
            .filter(|r| r.active_run.is_some_and(|a| a.state.is_active()))
            .count();
        let local_node = LocalNodeDto {
            host_name: self.system.host_name(),
            model: self.system.model(),
            repository_path,
            mounted,
            total_bytes,
            free_bytes,
            used_by_arka_bytes: usage.used_bytes.bytes(),
            version_count: usage.version_count,
            active_runs: u32::try_from(active_runs).unwrap_or(u32::MAX),
        };
        let mut resources: Vec<_> = resource_rows
            .iter()
            .map(|r| resource_node(r, by_id.get(&r.server_id).copied(), &*self.calendar, now))
            .collect();
        // An unplugged source: "Pendrive no conectado" (SDD §6.3.1). The mount table is
        // in memory (the `VolumeWatcher`), never a `statvfs` per resource.
        if let Some(storage) = &self.storage {
            let mounted_volumes: HashSet<_> = storage
                .volumes
                .mounted()
                .into_iter()
                .map(|v| v.uuid)
                .collect();
            for (node, row) in resources.iter_mut().zip(&resource_rows) {
                let Some(volume) = &row.source_volume else {
                    continue;
                };
                let is_mounted = mounted_volumes.contains(&volume.uuid);
                if let Some(dto) = node.source_volume.as_mut() {
                    dto.mounted = is_mounted;
                }
                if !is_mounted
                    && node.enabled
                    && !matches!(
                        node.line_state,
                        crate::dto::LineState::Copying | crate::dto::LineState::Restoring
                    )
                {
                    node.line_state = crate::dto::LineState::Offline;
                }
            }
        }
        // A restore writing into a resource beats any other state of its line (§14.3).
        let restoring = super::restore_support::restoring_plans(&*self.restores).await?;
        for node in resources.iter_mut().filter(|n| restoring.contains(&n.id)) {
            node.line_state = crate::dto::LineState::Restoring;
        }
        let destinations = match &self.storage {
            Some(storage) => self.add_storage(storage).await?,
            None => Vec::new(),
        };
        Ok(SchematicDto {
            local_node,
            servers: servers.iter().map(server_node).collect(),
            groups: group_summaries(&groups, &servers, &resources),
            resources,
            destinations,
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::execution::RunState;
    use arka_domain::shared::{ByteSize, RunId};
    use arka_time::SignedDuration;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::{LineState, MacModel, RunOutcomeDto};
    use crate::ports::{ActiveRunRow, LastRunRow, RepositoryUsage};
    use crate::testing::{TestEnv, resource_row, server_row};
    use arka_domain::inventory::ServerHealth;

    #[test]
    fn every_line_carries_its_transit_lock() {
        use crate::dto::TransitChannelDto;
        use crate::testing::{mysql_access, sftp_access};
        let env = TestEnv::new();
        let plain_db = match mysql_access() {
            arka_domain::inventory::Access::MySql {
                port, user, secret, ..
            } => arka_domain::inventory::Access::MySql {
                port,
                user,
                secret,
                tls: arka_domain::inventory::TlsMode::Disabled,
                tunnel: None,
                certificate: None,
            },
            other => other,
        };
        let server = env.seed_server("web-01", vec![plain_db, sftp_access(None)]);
        let mut row = server_row("web-01", ServerHealth::Online);
        row.id = server.id();
        let db = resource_row(&row, "shop");
        let files = resource_row(&row, "/var/www");
        let mut orphan = resource_row(&server_row("gone", ServerHealth::Online), "x");
        // No server of this read model: no transit lock (the projector writes it).
        orphan.transit = None;
        env.reader.set(vec![row], vec![db, files, orphan]);
        let dto = block_on(env.queries().ask(GetSchematic)).unwrap();
        let transit = |title: &str| {
            dto.resources
                .iter()
                .find(|r| r.title == title)
                .unwrap()
                .transit
        };
        let shop = transit("shop").unwrap();
        assert!(!shop.encrypted);
        assert_eq!(shop.channel, TransitChannelDto::PlainDatabase);
        let www = transit("/var/www").unwrap();
        assert!(www.encrypted);
        assert_eq!(www.channel, TransitChannelDto::Ssh);
        assert_eq!(transit("x"), None);
    }

    #[test]
    fn targets_and_source_volume_come_from_the_read_model() {
        use crate::dto::ResourceTargetDto;
        use crate::ports::SourceVolumeRow;
        use arka_domain::shared::DestinationId;
        use arka_domain::storage::VolumeUuid;

        let env = TestEnv::new();
        let web = server_row("web-01", ServerHealth::Online);
        let mut row = resource_row(&web, "/var/www");
        row.targets = vec![ResourceTargetDto {
            destination_id: DestinationId::new().to_string(),
            role: "copy".into(),
        }];
        row.source_volume = Some(SourceVolumeRow {
            uuid: VolumeUuid::new("1234-ABCD").unwrap(),
            label: "USB".into(),
            when_connected: true,
        });
        // The plan and server aggregates are empty: everything comes from `rm_resources`.
        env.reader.set(vec![web], vec![row]);
        let dto = block_on(env.queries().ask(GetSchematic)).unwrap();
        let node = &dto.resources[0];
        assert_eq!(node.targets.len(), 1);
        assert_eq!(node.targets[0].role, "copy");
        let volume = node.source_volume.as_ref().unwrap();
        assert_eq!(volume.label, "USB");
        assert!(volume.when_connected);
        assert!(
            !volume.mounted,
            "no storage context: the mount state is left false"
        );
    }

    #[test]
    fn composes_mac_node_servers_and_resources() {
        let env = TestEnv::new();
        let now = env.clock.now();
        let web = server_row("web-01", ServerHealth::Online);
        let crm = server_row("crm-db", ServerHealth::Offline);
        let mut copying = resource_row(&web, "shop");
        copying.active_run = Some(ActiveRunRow {
            run_id: RunId::new(),
            state: RunState::Running,
        });
        let mut healthy = resource_row(&web, "/var/www");
        healthy.last_run = Some(LastRunRow {
            run_id: RunId::new(),
            finished_at: now - SignedDuration::from_hours(2),
            succeeded: true,
            duration_ms: 1500,
            error: None,
            warnings: 0,
        });
        healthy.last_success_at = Some(now - SignedDuration::from_hours(2));
        healthy.next_run_at = Some(now + SignedDuration::from_hours(3));
        let offline = resource_row(&crm, "crm");
        env.reader
            .set(vec![web.clone(), crm], vec![copying, healthy, offline]);
        env.reader.set_usage(RepositoryUsage {
            used_bytes: ByteSize::new(4096),
            version_count: 12,
        });
        let dto = block_on(env.queries().ask(GetSchematic)).unwrap();
        assert_eq!(dto.local_node.host_name, "Mac mini de prueba");
        assert_eq!(dto.local_node.model, MacModel::MacMini);
        assert!(dto.local_node.mounted);
        assert_eq!(dto.local_node.used_by_arka_bytes, 4096);
        assert_eq!(dto.local_node.version_count, 12);
        assert_eq!(dto.local_node.active_runs, 1);
        assert_eq!(dto.servers.len(), 2);
        let states: Vec<_> = dto.resources.iter().map(|r| r.line_state).collect();
        assert_eq!(
            states,
            vec![LineState::Copying, LineState::Healthy, LineState::Offline]
        );
        assert!(dto.resources[0].active_run_id.is_some());
        assert_eq!(dto.resources[1].schedule_label, "Cada día a las 03:15");
        assert_eq!(
            dto.resources[1].last_run.as_ref().map(|r| r.outcome),
            Some(RunOutcomeDto::Succeeded)
        );
        assert_eq!(dto.resources[1].versions_max, Some(7));
    }

    #[test]
    fn includes_the_groups_and_the_group_of_each_server() {
        use arka_domain::shared::{
            Appearance, IconKey, IconRef, IdentityColor, PaletteColor, ServerGroupId,
        };

        use crate::dto::{IconRefDto, IdentitySourceDto};
        use crate::ports::ServerGroupRow;

        let env = TestEnv::new();
        let group = ServerGroupRow {
            id: ServerGroupId::new(),
            name: "Producción".into(),
            appearance: Appearance::colored(IdentityColor::Palette(PaletteColor::Identity2)),
            position: 0,
        };
        let mut web = server_row("web-01", ServerHealth::Online);
        web.group_id = Some(group.id);
        web.group_color = group.appearance.color;
        web.appearance.icon = Some(IconRef::Library(IconKey::new("store").unwrap()));
        let mut crm = server_row("crm-db", ServerHealth::Online);
        crm.appearance.color = IdentityColor::custom(300).ok();
        env.reader.set(
            vec![web.clone(), crm.clone()],
            vec![resource_row(&web, "shop"), resource_row(&crm, "crm")],
        );
        env.reader.set_groups(vec![group.clone()]);
        let dto = block_on(env.queries().ask(GetSchematic)).unwrap();
        assert_eq!(dto.groups.len(), 1);
        assert_eq!(dto.groups[0].server_count, 1);
        assert_eq!(dto.groups[0].plan_count, 1);
        assert_eq!(dto.servers[0].group_id, Some(group.id.to_string()));
        assert_eq!(dto.servers[1].group_id, None);
        // Identity: web inherits the group colour, crm has its own, the resources follow.
        assert_eq!(dto.servers[0].identity.source, IdentitySourceDto::Group);
        assert_eq!(dto.servers[0].identity.hue, PaletteColor::Identity2.hue());
        assert_eq!(
            dto.servers[0].identity.icon,
            Some(IconRefDto::Library {
                key: "store".into()
            })
        );
        assert_eq!(dto.servers[1].identity.source, IdentitySourceDto::Own);
        assert_eq!(dto.resources[0].identity, dto.servers[0].identity);
        assert_eq!(dto.resources[1].identity.hue, 300);
        assert_eq!(dto.groups[0].identity.source, IdentitySourceDto::Own);
    }

    #[test]
    fn unmounted_repository_does_not_fail() {
        let env = TestEnv::new();
        env.store.unmount();
        let dto = block_on(env.queries().ask(GetSchematic)).unwrap();
        assert!(!dto.local_node.mounted);
        assert_eq!(dto.local_node.repository_path, "/Users/test/ArkaBackups");
        assert!(dto.servers.is_empty());
    }
}
