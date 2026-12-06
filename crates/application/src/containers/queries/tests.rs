//! Queries of the Containers context over the in-memory fakes.
#![allow(clippy::unwrap_used, clippy::panic)]

use arka_time::SignedDuration;
use std::sync::atomic::Ordering;

use arka_domain::containers::{
    ContainerState, InventorySnapshot, UnreachableKind, UnreachableReason,
};
use arka_domain::inventory::ServerHealth;
use futures::executor::block_on;

use super::*;
use crate::commands::inputs::{AccessInput, DockerTransportInput, SshAuthInput};
use crate::containers::commands::{
    CreateContainerGroup, MarkDockerUnreachable, MoveContainerToGroup, ObserveContainers,
    PauseContainerMonitoring, ResumeContainerMonitoring, SetContainerMonitoring,
};
use crate::containers::dto::{
    ContainerStatusDto, ContainerTargetDto, MembershipReasonDto, MonitoringModeDto,
    ReachabilityDto, SelectorDto,
};
use crate::containers::testing::{ContainersEnv, container_id, observation};

fn map(env: &ContainersEnv) -> crate::containers::dto::ContainerMapDto {
    block_on(env.queries().ask(GetContainerMap)).unwrap()
}

#[test]
fn the_map_has_servers_containers_and_live_status() {
    let env = ContainersEnv::new();
    let web = env.seed_inventory(
        "web-01",
        &[("shop-db", Some(("shop", "db"))), ("traefik", None)],
    );
    let _plain = env.seed_plain_server("files-01");
    let m = map(&env);
    assert!(!m.paused);
    assert_eq!(m.servers.len(), 1, "only servers with Docker");
    let s = &m.servers[0];
    assert_eq!(s.container_count, 2);
    assert_eq!(s.running_count, 2);
    assert_eq!(s.reachability, ReachabilityDto::Reachable);
    assert_eq!(s.engine_version.as_deref(), Some("27.3.1"));
    assert!(s.live);
    assert_eq!(s.status, ContainerStatusDto::Running);
    assert!(
        m.containers
            .iter()
            .all(|c| c.status == ContainerStatusDto::Running)
    );
    assert_eq!(m.containers[0].project.as_deref(), Some("shop"));

    // A failed container is the most relevant status of the server.
    let mut failed = observation(1, "shop-db", Some(("shop", "db")));
    failed.state = ContainerState::exited(137, true).unwrap();
    env.advance(SignedDuration::from_secs(2));
    block_on(env.commands().dispatch(ObserveContainers {
        server_id: web,
        snapshot: InventorySnapshot {
            engine_version: "27.3.1".into(),
            containers: vec![failed, observation(2, "traefik", None)],
        },
    }))
    .unwrap();
    let m = map(&env);
    assert_eq!(m.servers[0].status, ContainerStatusDto::Failed);
    assert_eq!(m.servers[0].problem_count, 1);
    let db = m.containers.iter().find(|c| c.name == "shop-db").unwrap();
    assert_eq!(db.exit_code, Some(137));
    assert!(db.oom_killed);
}

#[test]
fn off_paused_unreachable_and_offline_mean_no_data() {
    let env = ContainersEnv::new();
    let web = env.seed_inventory("web-01", &[("shop-db", None)]);
    let no_data = |env: &ContainersEnv| {
        let m = map(env);
        (!m.servers[0].live)
            && m.servers[0].status == ContainerStatusDto::NoData
            && m.containers[0].status == ContainerStatusDto::NoData
    };
    assert!(!no_data(&env));
    // Off: the last inventory stays, marked without data; the badge still counts it.
    block_on(env.commands().dispatch(SetContainerMonitoring {
        server_id: web.to_string(),
        mode: MonitoringModeDto::Off,
    }))
    .unwrap();
    assert!(no_data(&env));
    assert_eq!(map(&env).servers[0].container_count, 1);
    block_on(env.commands().dispatch(SetContainerMonitoring {
        server_id: web.to_string(),
        mode: MonitoringModeDto::OnDemand,
    }))
    .unwrap();
    // The global pause.
    block_on(env.commands().dispatch(PauseContainerMonitoring)).unwrap();
    assert!(map(&env).paused);
    assert!(no_data(&env));
    block_on(env.commands().dispatch(ResumeContainerMonitoring)).unwrap();
    assert!(!no_data(&env));
    // Docker unreachable: reason and detail.
    env.advance(SignedDuration::from_secs(2));
    block_on(env.commands().dispatch(MarkDockerUnreachable {
        server_id: web,
        reason: UnreachableReason::new(UnreachableKind::SocketPermission, "permission denied"),
    }))
    .unwrap();
    let m = map(&env);
    assert!(no_data(&env));
    assert_eq!(m.servers[0].reachability, ReachabilityDto::Unreachable);
    assert_eq!(
        m.servers[0].unreachable_detail.as_deref(),
        Some("permission denied")
    );
    // Back, but the server is offline.
    env.advance(SignedDuration::from_secs(2));
    block_on(env.commands().dispatch(ObserveContainers {
        server_id: web,
        snapshot: InventorySnapshot {
            engine_version: "27.3.1".into(),
            containers: vec![observation(1, "shop-db", None)],
        },
    }))
    .unwrap();
    assert!(!no_data(&env));
    env.set_health(web, ServerHealth::Offline);
    assert!(no_data(&env));
}

#[test]
fn groups_resolve_in_the_map_and_a_recreated_container_keeps_its_group() {
    let env = ContainersEnv::new();
    let web = env.seed_inventory("web-01", &[("shop-db", None), ("cron", None)]);
    let g = block_on(env.commands().dispatch(CreateContainerGroup {
        name: "Tienda online".into(),
        color: None,
        icon: None,
    }))
    .unwrap();
    block_on(env.commands().dispatch(MoveContainerToGroup {
        target: ContainerTargetDto::Container {
            server_id: web.to_string(),
            name: "shop-db".into(),
        },
        group_id: Some(g.to_string()),
    }))
    .unwrap();
    let m = map(&env);
    let db = m.containers.iter().find(|c| c.name == "shop-db").unwrap();
    assert_eq!(db.group_id.as_deref(), Some(g.to_string().as_str()));
    assert_eq!(db.membership, Some(MembershipReasonDto::Exact));
    assert_eq!(m.groups[0].container_count, 1);
    assert!(m.groups[0].unmatched_selectors.is_empty());
    // `docker compose up`: another id, same name.
    env.advance(SignedDuration::from_secs(2));
    block_on(env.commands().dispatch(ObserveContainers {
        server_id: web,
        snapshot: InventorySnapshot {
            engine_version: "27.3.1".into(),
            containers: vec![observation(77, "shop-db", None)],
        },
    }))
    .unwrap();
    let m = map(&env);
    let db = m.containers.iter().find(|c| c.name == "shop-db").unwrap();
    assert_eq!(db.id, container_id(77).to_string());
    assert_eq!(db.group_id.as_deref(), Some(g.to_string().as_str()));
    // The rule of "cron" (gone) would show as without matches.
    assert_eq!(env.events_named("ContainerRecreated"), 1);
}

#[test]
fn the_preview_shows_who_enters_and_who_leaves() {
    let env = ContainersEnv::new();
    let web = env.seed_inventory(
        "web-01",
        &[("db-shop", None), ("db-crm", None), ("traefik", None)],
    );
    let first = block_on(env.commands().dispatch(CreateContainerGroup {
        name: "Bases de datos".into(),
        color: None,
        icon: None,
    }))
    .unwrap();
    block_on(env.commands().dispatch(MoveContainerToGroup {
        target: ContainerTargetDto::Container {
            server_id: web.to_string(),
            name: "db-crm".into(),
        },
        group_id: Some(first.to_string()),
    }))
    .unwrap();
    // A new group with `db-*`: db-shop enters, db-crm stays in the earlier group.
    let preview = block_on(env.queries().ask(PreviewGroupMembership {
        group_id: None,
        selectors: vec![
            SelectorDto::Pattern {
                server_id: None,
                name: Some("db-*".into()),
                image: None,
            },
            SelectorDto::Pattern {
                server_id: None,
                name: Some("nothing-*".into()),
                image: None,
            },
        ],
    }))
    .unwrap();
    let names = |v: &Vec<crate::containers::dto::ContainerRefDto>| {
        v.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(names(&preview.entering), vec!["db-shop"]);
    assert_eq!(names(&preview.shadowed), vec!["db-crm"]);
    assert_eq!(preview.unmatched_selectors, vec![1]);
    // Editing the first group to only `traefik`: db-crm would leave.
    let preview = block_on(env.queries().ask(PreviewGroupMembership {
        group_id: Some(first.to_string()),
        selectors: vec![SelectorDto::Container {
            server_id: web.to_string(),
            name: "traefik".into(),
        }],
    }))
    .unwrap();
    assert_eq!(names(&preview.leaving), vec!["db-crm"]);
    assert_eq!(names(&preview.entering), vec!["traefik"]);
}

#[test]
fn the_detail_never_connects_with_off_or_paused() {
    let env = ContainersEnv::new();
    let web = env.seed_inventory("web-01", &[("shop-db", None)]);
    let ask = || {
        block_on(env.queries().ask(GetContainerDetail {
            server_id: web.to_string(),
            container_id: container_id(1).to_string(),
        }))
        .unwrap()
    };
    let detail = ask();
    assert!(detail.live.is_some());
    assert_eq!(env.inspector.calls.load(Ordering::SeqCst), 1);
    block_on(env.commands().dispatch(PauseContainerMonitoring)).unwrap();
    assert!(ask().live.is_none());
    block_on(env.commands().dispatch(ResumeContainerMonitoring)).unwrap();
    block_on(env.commands().dispatch(SetContainerMonitoring {
        server_id: web.to_string(),
        mode: MonitoringModeDto::Off,
    }))
    .unwrap();
    assert!(ask().live.is_none());
    assert_eq!(
        env.inspector.calls.load(Ordering::SeqCst),
        1,
        "no new connection"
    );
    // An engine error is reported, not raised.
    block_on(env.commands().dispatch(SetContainerMonitoring {
        server_id: web.to_string(),
        mode: MonitoringModeDto::Always,
    }))
    .unwrap();
    env.inspector.fail.store(true, Ordering::SeqCst);
    let detail = ask();
    assert!(detail.live.is_none());
    assert!(detail.live_error.is_some());
}

#[test]
fn docker_access_inputs_build_the_transport() {
    let server = arka_domain::shared::ServerId::new();
    let input = AccessInput::Docker {
        transport: DockerTransportInput::Ssh {
            port: None,
            user: "root".into(),
            auth: SshAuthInput::Password {
                password: Some("pw".to_owned().into()),
            },
            socket: Some("/run/user/1000/docker.sock".into()),
        },
        monitoring: None,
    };
    input.check().unwrap();
    let draft = input.build(server, None).unwrap();
    assert_eq!(draft.secrets.len(), 1);
    let arka_domain::inventory::Access::Docker {
        transport: arka_domain::inventory::DockerTransport::Ssh { socket, .. },
        monitoring,
    } = &draft.access
    else {
        panic!("docker ssh expected")
    };
    assert_eq!(socket.as_str(), "/run/user/1000/docker.sock");
    assert_eq!(
        *monitoring,
        arka_domain::inventory::MonitoringMode::OnDemand
    );
    // Editing keeps the stored mode and the secret.
    let again = AccessInput::Docker {
        transport: DockerTransportInput::Ssh {
            port: None,
            user: "root".into(),
            auth: SshAuthInput::Password { password: None },
            socket: None,
        },
        monitoring: None,
    };
    let kept = again.build(server, Some(&draft.access)).unwrap();
    assert!(kept.secrets.is_empty());
    let bad = AccessInput::Docker {
        transport: DockerTransportInput::Sftp {
            socket: Some("docker.sock".into()),
        },
        monitoring: None,
    };
    assert!(bad.check().is_err());
}
