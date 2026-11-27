//! `MoveContainerToGroup`: dragging a container (or a whole compose project) onto a group,
//! or "Mover a grupo ▸". Its exact rules leave the other groups and the destination gets
//! one, in the same transaction (SDD §6.9). `group: None` = "Sin grupo".

use std::sync::Arc;

use arka_domain::containers::{
    ComposeProject, ContainerGroup, ContainerGroupId, ContainerName, GroupMembershipResolver,
    MembershipSelector,
};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{ContainerTargetDto, MoveOutcomeDto, ShadowDto};
use crate::containers::ports::{ContainerGroupRepository, ContainerInventoryRepository};
use crate::containers::support::facts;
use crate::error::AppError;
use crate::ports::Clock;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MoveContainerToGroup {
    pub target: ContainerTargetDto,
    /// `None` = "Sin grupo".
    #[cfg_attr(feature = "ipc", serde(default))]
    pub group_id: Option<String>,
}

enum Target {
    Container(ServerId, ContainerName),
    Project(ServerId, ComposeProject),
}

impl MoveContainerToGroup {
    fn parse(&self) -> Result<(Target, Option<ContainerGroupId>), AppError> {
        let target = match &self.target {
            ContainerTargetDto::Container { server_id, name } => {
                Target::Container(parse_id(server_id)?, ContainerName::new(name)?)
            }
            ContainerTargetDto::Project { server_id, project } => {
                Target::Project(parse_id(server_id)?, ComposeProject::new(project)?)
            }
        };
        let group = self.group_id.as_deref().map(parse_id).transpose()?;
        Ok((target, group))
    }
}

impl Command for MoveContainerToGroup {
    type Output = MoveOutcomeDto;
    const NAME: &'static str = "MoveContainerToGroup";

    fn validate(&self) -> Result<(), AppError> {
        self.parse().map(drop)
    }
}

pub struct MoveContainerToGroupHandler {
    groups: Arc<dyn ContainerGroupRepository>,
    inventories: Arc<dyn ContainerInventoryRepository>,
    clock: Arc<dyn Clock>,
}

impl MoveContainerToGroupHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            groups: ctx.groups.clone(),
            inventories: ctx.inventories.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

fn shadow_text(selector: &MembershipSelector) -> String {
    match selector {
        MembershipSelector::Pattern { name, image, .. } => [
            name.as_ref().map(ToString::to_string),
            image.as_ref().map(|i| format!("imagen {i}")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · "),
        _ => String::new(),
    }
}

#[async_trait]
impl CommandHandler<MoveContainerToGroup> for MoveContainerToGroupHandler {
    async fn handle(&self, cmd: MoveContainerToGroup) -> Result<MoveOutcomeDto, AppError> {
        let (target, destination) = cmd.parse()?;
        let now = self.clock.now();
        let mut groups = self.groups.list().await?;
        if let Some(id) = destination
            && !groups.iter().any(|g| g.id() == id)
        {
            return Err(AppError::not_found("container_group", id));
        }
        let server = match &target {
            Target::Container(s, _) | Target::Project(s, _) => *s,
        };
        let inventory = self
            .inventories
            .get(server)
            .await?
            .ok_or_else(|| AppError::not_found("container_inventory", server))?;
        let all: Vec<_> = inventory
            .containers()
            .iter()
            .map(|c| (server, c.clone()))
            .collect();
        // The container that decides the warning (the first of a project).
        let probe = match &target {
            Target::Container(_, name) => {
                let (_, c) = all
                    .iter()
                    .find(|(_, c)| c.name == *name)
                    .ok_or_else(|| AppError::not_found("container", name))?;
                let f = facts(server, c);
                // Its siblings stay where they are: a project rule becomes their own rules.
                let siblings: Vec<_> = all
                    .iter()
                    .filter(|(_, o)| o.id != c.id && o.project.is_some() && o.project == c.project)
                    .map(|(s, o)| facts(*s, o))
                    .collect();
                for group in &mut groups {
                    group.split_project(&f, &siblings, now);
                    group.release(&f, now);
                }
                if let Some(group) = groups.iter_mut().find(|g| Some(g.id()) == destination) {
                    group.adopt(MembershipSelector::exact_for(&f), now);
                }
                Some(c.clone())
            }
            Target::Project(_, project) => {
                let members = crate::containers::support::project_members(&all, server, project);
                if members.is_empty() {
                    return Err(AppError::not_found("compose_project", project));
                }
                for group in &mut groups {
                    group.release_project(server, project, &members, now);
                }
                if let Some(group) = groups.iter_mut().find(|g| Some(g.id()) == destination) {
                    group.adopt(
                        MembershipSelector::ComposeProject {
                            server,
                            project: project.clone(),
                        },
                        now,
                    );
                }
                all.iter()
                    .find(|(_, c)| c.project.as_ref() == Some(project))
                    .map(|(_, c)| c.clone())
            }
        };
        for group in groups.iter_mut().filter(|g| g.has_pending_events()) {
            self.groups.save(group).await?;
        }
        let Some(probe) = probe else {
            return Ok(MoveOutcomeDto::default());
        };
        let f = facts(server, &probe);
        let resolved = GroupMembershipResolver::resolve(&groups, &f).map(|m| m.group);
        if resolved == destination {
            return Ok(MoveOutcomeDto::default());
        }
        let winner: Option<&ContainerGroup> =
            resolved.and_then(|id| groups.iter().find(|g| g.id() == id));
        Ok(MoveOutcomeDto {
            shadowed_by: winner.map(|g| ShadowDto {
                group_id: g.id().to_string(),
                group_name: g.name().to_string(),
                pattern: g
                    .selectors()
                    .iter()
                    .find(|s| !s.is_exact() && s.matches(&f))
                    .map(shadow_text)
                    .unwrap_or_default(),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::containers::NamePattern;
    use futures::executor::block_on;

    use super::*;
    use crate::containers::commands::{CreateContainerGroup, SetContainerGroupSelectors};
    use crate::containers::dto::SelectorDto;
    use crate::containers::testing::ContainersEnv;

    fn create(env: &ContainersEnv, name: &str) -> ContainerGroupId {
        block_on(env.commands().dispatch(CreateContainerGroup {
            name: name.into(),
            color: None,
            icon: None,
        }))
        .unwrap()
    }

    fn move_to(
        env: &ContainersEnv,
        server: ServerId,
        name: &str,
        group: Option<ContainerGroupId>,
    ) -> MoveOutcomeDto {
        block_on(env.commands().dispatch(MoveContainerToGroup {
            target: ContainerTargetDto::Container {
                server_id: server.to_string(),
                name: name.into(),
            },
            group_id: group.map(|g| g.to_string()),
        }))
        .unwrap()
    }

    #[test]
    fn moving_between_groups_keeps_one_exact_rule() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory(
            "web-01",
            &[("shop-db", Some(("shop", "db"))), ("traefik", None)],
        );
        let a = create(&env, "Tienda online");
        let b = create(&env, "Bases de datos");
        assert_eq!(
            move_to(&env, server, "shop-db", Some(a)),
            MoveOutcomeDto::default()
        );
        move_to(&env, server, "shop-db", Some(b));
        assert!(env.group(a).selectors().is_empty(), "left the first group");
        assert!(matches!(
            env.group(b).selectors(),
            [MembershipSelector::ComposeService { .. }]
        ));
        move_to(&env, server, "traefik", Some(a));
        assert!(matches!(
            env.group(a).selectors(),
            [MembershipSelector::Container { .. }]
        ));
        // Back to "Sin grupo".
        move_to(&env, server, "traefik", None);
        assert!(env.group(a).selectors().is_empty());
    }

    #[test]
    fn an_earlier_pattern_is_reported() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("db-shop", None)]);
        let dbs = create(&env, "Bases de datos");
        let shop = create(&env, "Tienda online");
        block_on(env.commands().dispatch(SetContainerGroupSelectors {
            group_id: dbs.to_string(),
            selectors: vec![SelectorDto::Pattern {
                server_id: None,
                name: Some("db-*".into()),
                image: None,
            }],
        }))
        .unwrap();
        let outcome = move_to(&env, server, "db-shop", Some(shop));
        let shadow = outcome.shadowed_by.unwrap();
        assert_eq!(shadow.group_name, "Bases de datos");
        assert_eq!(
            shadow.pattern,
            NamePattern::new("db-*").unwrap().to_string()
        );
    }

    #[test]
    fn one_container_leaves_a_project_group_and_its_siblings_stay() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory(
            "web-01",
            &[
                ("shop-db", Some(("shop", "db"))),
                ("shop-api", Some(("shop", "api"))),
            ],
        );
        let a = create(&env, "A");
        let b = create(&env, "B");
        block_on(env.commands().dispatch(MoveContainerToGroup {
            target: ContainerTargetDto::Project {
                server_id: server.to_string(),
                project: "shop".into(),
            },
            group_id: Some(a.to_string()),
        }))
        .unwrap();
        assert_eq!(
            move_to(&env, server, "shop-api", Some(b)),
            MoveOutcomeDto::default()
        );
        assert!(matches!(
            env.group(a).selectors(),
            [MembershipSelector::ComposeService { service, .. }] if service.as_str() == "db"
        ));
    }

    #[test]
    fn a_whole_project_moves_with_one_rule() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory(
            "web-01",
            &[
                ("shop-db", Some(("shop", "db"))),
                ("shop-api", Some(("shop", "api"))),
            ],
        );
        let a = create(&env, "A");
        let b = create(&env, "B");
        move_to(&env, server, "shop-api", Some(a));
        block_on(env.commands().dispatch(MoveContainerToGroup {
            target: ContainerTargetDto::Project {
                server_id: server.to_string(),
                project: "shop".into(),
            },
            group_id: Some(b.to_string()),
        }))
        .unwrap();
        assert!(
            env.group(a).selectors().is_empty(),
            "the service rule left A"
        );
        assert!(matches!(
            env.group(b).selectors(),
            [MembershipSelector::ComposeProject { .. }]
        ));
        let err = block_on(env.commands().dispatch(MoveContainerToGroup {
            target: ContainerTargetDto::Container {
                server_id: server.to_string(),
                name: "ghost".into(),
            },
            group_id: None,
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
