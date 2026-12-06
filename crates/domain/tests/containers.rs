//! Containers context (SDD §6.8, §6.9, §18): inventory transitions, restart loops, groups,
//! the membership resolver (with properties) and the monitoring mode of a server.
#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]

use arka_domain::DomainError;
use arka_domain::DomainEvent;
use arka_domain::containers::{
    ComposeProject, ComposeService, ContainerEvent, ContainerFacts, ContainerGroup,
    ContainerGroupId, ContainerGroupName, ContainerHealth, ContainerId, ContainerInventory,
    ContainerName, ContainerObservation, ContainerState, ContainerStatus, DockerReachability,
    GroupMembershipResolver, ImageRef, InventorySnapshot, MembershipReason, MembershipSelector,
    NamePattern, REPORT_EVERY, UnreachableKind, UnreachableReason, compact_container_groups,
    reorder_container_groups,
};
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, Host, KeyFilePath, MonitoringMode, Port, SecretRef,
    Server, ServerName, SocketPath, SshAuth, TransitChannel, Username,
};
use arka_domain::shared::{IdentityColor, PaletteColor, ServerId};
use arka_time::{SignedDuration, Timestamp};
use proptest::prelude::*;

fn t0() -> Timestamp {
    arka_time::utc_at(2026, 11, 27, 10, 0, 0).unwrap()
}

fn id(n: u8) -> ContainerId {
    ContainerId::new(format!("{:0>64}", format!("{n:x}"))).unwrap()
}

fn obs(n: u8, name: &str, state: ContainerState) -> ContainerObservation {
    ContainerObservation {
        id: id(n),
        name: ContainerName::new(name).unwrap(),
        image: ImageRef::new("mysql:8.4").unwrap(),
        project: None,
        service: None,
        state,
        health: ContainerHealth::None,
        started_at: Some(t0() - SignedDuration::from_hours(96)),
        restart_count: None,
        ports: vec![],
    }
}

fn snap(containers: Vec<ContainerObservation>) -> InventorySnapshot {
    InventorySnapshot {
        engine_version: "27.3.1".into(),
        containers,
    }
}

fn names(events: &[DomainEvent]) -> Vec<&'static str> {
    events.iter().map(DomainEvent::name).collect()
}

fn container_events(events: Vec<DomainEvent>) -> Vec<ContainerEvent> {
    events
        .into_iter()
        .map(|e| match e {
            DomainEvent::Containers(c) => c,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

const RUNNING: ContainerState = ContainerState::Running;

#[test]
fn the_first_observation_discovers_everything() {
    let mut inv = ContainerInventory::new(ServerId::new());
    inv.observe(
        snap(vec![
            obs(1, "shop-db", RUNNING),
            obs(2, "shop-api", RUNNING),
        ]),
        t0(),
    )
    .unwrap();
    let events = container_events(inv.pull_events());
    assert!(matches!(
        events[0],
        ContainerEvent::DockerReachable {
            recovered: false,
            ..
        }
    ));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ContainerEvent::ContainerDiscovered { initial: true, .. }))
            .count(),
        2
    );
    assert!(matches!(
        events.last(),
        Some(ContainerEvent::ContainerInventoryObserved {
            containers: 2,
            running: 2,
            ..
        })
    ));
    // Sorted by name.
    assert_eq!(inv.containers()[0].name.as_str(), "shop-api");
}

#[test]
fn an_identical_observation_records_nothing() {
    let mut inv = ContainerInventory::new(ServerId::new());
    inv.observe(snap(vec![obs(1, "shop-db", RUNNING)]), t0())
        .unwrap();
    inv.pull_events();
    for s in 1..=10 {
        inv.observe(
            snap(vec![obs(1, "shop-db", RUNNING)]),
            t0() + SignedDuration::from_secs(2 * s),
        )
        .unwrap();
        assert!(!inv.has_pending_events(), "observation {s}");
    }
    // …until it was not reported for a while: only the heartbeat.
    inv.observe(snap(vec![obs(1, "shop-db", RUNNING)]), t0() + REPORT_EVERY)
        .unwrap();
    assert_eq!(
        names(&inv.pull_events()),
        vec!["ContainerInventoryObserved"]
    );
}

#[test]
fn transitions_are_reported_once() {
    let mut inv = ContainerInventory::new(ServerId::new());
    inv.observe(snap(vec![obs(1, "shop-db", RUNNING)]), t0())
        .unwrap();
    inv.pull_events();
    let oom = ContainerState::exited(137, true).unwrap();
    inv.observe(
        snap(vec![obs(1, "shop-db", oom)]),
        t0() + SignedDuration::from_secs(2),
    )
    .unwrap();
    let events = container_events(inv.pull_events());
    assert!(matches!(
        &events[0],
        ContainerEvent::ContainerStateChanged { from: ContainerState::Running, to, .. } if *to == oom
    ));
    assert_eq!(inv.containers()[0].status(), ContainerStatus::Failed);
    inv.observe(
        snap(vec![obs(1, "shop-db", oom)]),
        t0() + SignedDuration::from_secs(4),
    )
    .unwrap();
    assert!(!inv.has_pending_events());

    let mut unhealthy = obs(1, "shop-db", RUNNING);
    unhealthy.health = ContainerHealth::Unhealthy;
    inv.observe(snap(vec![unhealthy]), t0() + SignedDuration::from_secs(6))
        .unwrap();
    assert_eq!(
        names(&inv.pull_events()),
        vec![
            "ContainerStateChanged",
            "ContainerHealthChanged",
            "ContainerInventoryObserved"
        ]
    );
    assert_eq!(inv.containers()[0].status(), ContainerStatus::Degraded);
}

#[test]
fn vanished_and_recreated_containers() {
    let mut inv = ContainerInventory::new(ServerId::new());
    inv.observe(
        snap(vec![obs(1, "shop-db", RUNNING), obs(2, "cron", RUNNING)]),
        t0(),
    )
    .unwrap();
    inv.pull_events();
    // `docker compose up` recreated shop-db (new id, same name) and cron is gone.
    inv.observe(
        snap(vec![obs(3, "shop-db", RUNNING)]),
        t0() + SignedDuration::from_secs(2),
    )
    .unwrap();
    let events = container_events(inv.pull_events());
    assert!(events.iter().any(|e| matches!(
        e,
        ContainerEvent::ContainerRecreated { previous_id, container_id, .. }
            if *previous_id == id(1) && *container_id == id(3)
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ContainerEvent::ContainerVanished { name, .. } if name.as_str() == "cron"
    )));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, ContainerEvent::ContainerDiscovered { .. }))
    );
    assert_eq!(inv.containers().len(), 1);
}

#[test]
fn a_restart_loop_is_detected_once() {
    let mut inv = ContainerInventory::new(ServerId::new());
    let mut c = obs(1, "shop-api", RUNNING);
    inv.observe(snap(vec![c.clone()]), t0()).unwrap();
    inv.pull_events();
    let mut loops = 0;
    for i in 1..=5 {
        // Every restart moves `started_at`.
        c.started_at = Some(t0() + SignedDuration::from_secs(30 * i));
        inv.observe(
            snap(vec![c.clone()]),
            t0() + SignedDuration::from_secs(30 * i + 1),
        )
        .unwrap();
        loops += inv
            .pull_events()
            .iter()
            .filter(|e| e.name() == "ContainerRestartLoopDetected")
            .count();
    }
    assert_eq!(loops, 1, "reported once");
    assert!(inv.containers()[0].restarts.in_loop());
    assert_eq!(inv.containers()[0].status(), ContainerStatus::Degraded);
    // Quiet for 10 minutes: the loop calms down (and could be reported again).
    inv.observe(snap(vec![c.clone()]), t0() + SignedDuration::from_mins(20))
        .unwrap();
    assert!(!inv.containers()[0].restarts.in_loop());
    assert_eq!(inv.containers()[0].status(), ContainerStatus::Running);
}

#[test]
fn restart_counts_catch_restarts_between_observations() {
    let mut inv = ContainerInventory::new(ServerId::new());
    let mut c = obs(1, "worker", RUNNING);
    c.restart_count = Some(2);
    inv.observe(snap(vec![c.clone()]), t0()).unwrap();
    inv.pull_events();
    c.restart_count = Some(5);
    inv.observe(snap(vec![c]), t0() + SignedDuration::from_secs(60))
        .unwrap();
    let events = container_events(inv.pull_events());
    assert!(events.iter().any(|e| matches!(
        e,
        ContainerEvent::ContainerRestartLoopDetected { restarts: 3, .. }
    )));
}

#[test]
fn unreachable_and_back() {
    let mut inv = ContainerInventory::new(ServerId::new());
    inv.observe(snap(vec![obs(1, "shop-db", RUNNING)]), t0())
        .unwrap();
    inv.pull_events();
    let denied = UnreachableReason::new(UnreachableKind::SocketPermission, "permission denied");
    inv.mark_unreachable(denied.clone(), t0() + SignedDuration::from_secs(2))
        .unwrap();
    assert_eq!(names(&inv.pull_events()), vec!["DockerUnreachable"]);
    // Same reason: nothing new.
    inv.mark_unreachable(denied, t0() + SignedDuration::from_secs(4))
        .unwrap();
    assert!(!inv.has_pending_events());
    // The containers keep their last state.
    assert_eq!(inv.containers().len(), 1);
    assert!(matches!(
        inv.reachability(),
        DockerReachability::Unreachable { .. }
    ));
    inv.observe(
        snap(vec![obs(1, "shop-db", RUNNING)]),
        t0() + SignedDuration::from_secs(6),
    )
    .unwrap();
    let events = container_events(inv.pull_events());
    assert!(matches!(
        events[0],
        ContainerEvent::DockerReachable {
            recovered: true,
            ..
        }
    ));
}

#[test]
fn invariants_of_an_observation() {
    let mut inv = ContainerInventory::new(ServerId::new());
    let err = inv
        .observe(snap(vec![obs(1, "a", RUNNING), obs(1, "b", RUNNING)]), t0())
        .unwrap_err();
    assert!(matches!(
        err,
        DomainError::InvalidValue {
            field: "container_id",
            ..
        }
    ));
    inv.observe(snap(vec![]), t0()).unwrap();
    let err = inv
        .observe(snap(vec![]), t0() - SignedDuration::from_secs(1))
        .unwrap_err();
    assert!(matches!(
        err,
        DomainError::InvalidValue {
            field: "observed_at",
            ..
        }
    ));
    assert!(ContainerState::exited(-2, false).is_err());
}

// --- Groups ----------------------------------------------------------------------------------

fn color() -> IdentityColor {
    IdentityColor::Palette(PaletteColor::Identity3)
}

fn group(name: &str, position: u32, selectors: Vec<MembershipSelector>) -> ContainerGroup {
    let mut g = ContainerGroup::create(
        ContainerGroupId::new(),
        ContainerGroupName::new(name).unwrap(),
        color(),
        None,
        position,
        t0(),
    );
    g.set_selectors(selectors, t0()).unwrap();
    g.pull_events();
    g
}

struct Owned {
    server: ServerId,
    name: ContainerName,
    image: String,
    project: Option<ComposeProject>,
    service: Option<ComposeService>,
}

impl Owned {
    fn new(server: ServerId, name: &str, image: &str, compose: Option<(&str, &str)>) -> Self {
        Self {
            server,
            name: ContainerName::new(name).unwrap(),
            image: image.into(),
            project: compose.map(|(p, _)| ComposeProject::new(p).unwrap()),
            service: compose.map(|(_, s)| ComposeService::new(s).unwrap()),
        }
    }

    fn facts(&self) -> ContainerFacts<'_> {
        ContainerFacts {
            server: self.server,
            name: &self.name,
            image: &self.image,
            project: self.project.as_ref(),
            service: self.service.as_ref(),
        }
    }
}

fn pattern(name: Option<&str>, image: Option<&str>) -> MembershipSelector {
    MembershipSelector::pattern(
        None,
        name.map(|n| NamePattern::new(n).unwrap()),
        image.map(|i| NamePattern::new(i).unwrap()),
    )
    .unwrap()
}

#[test]
fn group_rules_and_invariants() {
    assert!(MembershipSelector::pattern(None, None, None).is_err());
    let server = ServerId::new();
    let exact = MembershipSelector::Container {
        server,
        name: ContainerName::new("traefik").unwrap(),
    };
    let mut g = group("Web", 0, vec![]);
    assert!(
        g.set_selectors(vec![exact.clone(), exact.clone()], t0())
            .is_err(),
        "no duplicated rules"
    );
    assert!(g.adopt(exact.clone(), t0()));
    assert!(!g.adopt(exact, t0()), "already there");
    let events = g.pull_events();
    assert_eq!(events.len(), 1, "one selectors event per change");
    g.rename(ContainerGroupName::new("Web").unwrap(), t0());
    assert!(!g.has_pending_events());
    g.change_appearance(IdentityColor::Palette(PaletteColor::Identity5), None, t0());
    assert_eq!(
        names(&g.pull_events()),
        vec!["ContainerGroupAppearanceChanged"]
    );
}

#[test]
fn reorder_and_compact() {
    let mut groups = vec![
        group("A", 0, vec![]),
        group("B", 1, vec![]),
        group("C", 2, vec![]),
    ];
    let order = vec![groups[2].id(), groups[0].id(), groups[1].id()];
    let event = reorder_container_groups(&mut groups, &order, t0()).unwrap();
    assert!(event.is_some());
    assert_eq!(groups[2].position(), 0);
    assert!(reorder_container_groups(&mut groups, &order[..2], t0()).is_err());
    assert!(
        reorder_container_groups(&mut groups, &order, t0())
            .unwrap()
            .is_none()
    );
    groups.remove(0);
    let moved = compact_container_groups(&mut groups);
    assert_eq!(moved.len(), 1);
    let positions: Vec<_> = groups.iter().map(ContainerGroup::position).collect();
    assert_eq!(positions, vec![0, 1]);
}

#[test]
fn first_group_by_position_wins_and_exact_beats_pattern_inside_a_group() {
    let server = ServerId::new();
    let db = Owned::new(server, "db-shop", "mysql:8.4", Some(("shop", "db")));
    let pinned = MembershipSelector::exact_for(&db.facts());
    assert!(matches!(pinned, MembershipSelector::ComposeService { .. }));
    let databases = group("Bases de datos", 0, vec![pattern(Some("db-*"), None)]);
    let shop = group("Tienda online", 1, vec![pinned.clone()]);
    let groups = vec![shop.clone(), databases.clone()];
    let m = GroupMembershipResolver::resolve(&groups, &db.facts()).unwrap();
    assert_eq!(m.group, databases.id());
    assert_eq!(m.reason, MembershipReason::Pattern);
    // The pattern of the earlier group shadows where it was dragged.
    let shadow = GroupMembershipResolver::shadowing(&groups, &db.facts()).unwrap();
    assert_eq!(shadow.pinned_to, shop.id());
    assert_eq!(shadow.winner, databases.id());
    // Within one group the exact rule is the reason.
    let both = group("Todo", 0, vec![pattern(Some("db-*"), None), pinned]);
    let m = GroupMembershipResolver::resolve(&[both], &db.facts()).unwrap();
    assert_eq!(m.reason, MembershipReason::Exact);
    // No rule: "Sin grupo".
    let other = Owned::new(server, "cron", "alpine", None);
    assert!(GroupMembershipResolver::resolve(&groups, &other.facts()).is_none());
}

#[test]
fn moving_a_container_releases_its_exact_rules() {
    let server = ServerId::new();
    let api = Owned::new(server, "shop-api", "acme/api:2.1", Some(("shop", "api")));
    let mut a = group("A", 0, vec![MembershipSelector::exact_for(&api.facts())]);
    assert!(a.release(&api.facts(), t0()));
    assert!(a.selectors().is_empty());
    // Releasing a project removes the project, its services and its containers.
    let worker = Owned::new(
        server,
        "shop-worker",
        "acme/worker",
        Some(("shop", "worker")),
    );
    let project = ComposeProject::new("shop").unwrap();
    let mut b = group(
        "B",
        1,
        vec![
            MembershipSelector::ComposeProject {
                server,
                project: project.clone(),
            },
            MembershipSelector::exact_for(&worker.facts()),
            pattern(Some("shop-*"), None),
        ],
    );
    assert!(b.release_project(server, &project, &[api.facts(), worker.facts()], t0()));
    assert_eq!(b.selectors().len(), 1, "patterns stay");
}

fn arb_name() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "db-shop", "db-crm", "shop-api", "shop-web", "traefik", "grafana", "cron", "redis",
    ])
    .prop_map(str::to_owned)
}

fn arb_selector(servers: Vec<ServerId>) -> impl Strategy<Value = MembershipSelector> {
    let s1 = servers.clone();
    let s2 = servers.clone();
    prop_oneof![
        (prop::sample::select(s1), arb_name()).prop_map(|(server, name)| {
            MembershipSelector::Container {
                server,
                name: ContainerName::new(name).unwrap(),
            }
        }),
        (
            prop::option::of(prop::sample::select(s2)),
            prop::sample::select(vec!["db-*", "shop-*", "*a*", "gra*"])
        )
            .prop_map(|(server, p)| MembershipSelector::pattern(
                server,
                Some(NamePattern::new(p).unwrap()),
                None
            )
            .unwrap()),
        prop::sample::select(vec!["*mysql*", "*redis*"]).prop_map(|i| MembershipSelector::pattern(
            None,
            None,
            Some(NamePattern::new(i).unwrap())
        )
        .unwrap()),
    ]
}

proptest! {
    /// Every container in exactly one group (or none), the first by position whose rule
    /// matches; and a recreated container (another Docker id, same name) keeps its group.
    #[test]
    fn membership_properties(
        rules in prop::collection::vec(prop::collection::vec(arb_selector(vec![ServerId::from_uuid(uuid::Uuid::from_u128(1)), ServerId::from_uuid(uuid::Uuid::from_u128(2))]), 0..4), 0..5),
        containers in prop::collection::vec((0u128..2, arb_name(), prop::sample::select(vec!["mysql:8.4", "redis:7", "grafana/grafana"])), 1..12),
        shuffle in any::<u64>(),
    ) {
        let servers = [ServerId::from_uuid(uuid::Uuid::from_u128(1)), ServerId::from_uuid(uuid::Uuid::from_u128(2))];
        let mut groups: Vec<ContainerGroup> = Vec::new();
        for (i, mut selectors) in rules.into_iter().enumerate() {
            selectors.dedup();
            let mut unique = Vec::new();
            for s in selectors { if !unique.contains(&s) { unique.push(s); } }
            groups.push(group(&format!("G{i}"), u32::try_from(i).unwrap(), unique));
        }
        let owned: Vec<Owned> = containers.iter().map(|(s, n, img)| Owned::new(servers[usize::try_from(*s).unwrap()], n, img, None)).collect();
        let facts: Vec<_> = owned.iter().map(Owned::facts).collect();
        // The order of the list given to the resolver does not matter: only `position`.
        let mut shuffled = groups.clone();
        let k = usize::try_from(shuffle % u64::try_from(shuffled.len().max(1)).unwrap()).unwrap();
        shuffled.rotate_left(k);
        let a = GroupMembershipResolver::resolve_all(&groups, &facts);
        let b = GroupMembershipResolver::resolve_all(&shuffled, &facts);
        prop_assert_eq!(&a, &b);
        for (c, m) in facts.iter().zip(&a) {
            let first = groups.iter().find(|g| g.selectors().iter().any(|s| s.matches(c)));
            prop_assert_eq!(m.map(|m| m.group), first.map(ContainerGroup::id));
        }
        // Recreated: same stable facts → same group (ids never take part).
        let again: Vec<Owned> = containers.iter().map(|(s, n, img)| Owned::new(servers[usize::try_from(*s).unwrap()], n, img, None)).collect();
        let again_facts: Vec<_> = again.iter().map(Owned::facts).collect();
        prop_assert_eq!(GroupMembershipResolver::resolve_all(&groups, &again_facts), a);
    }

    /// Observing the same snapshot twice never emits a transition.
    #[test]
    fn observing_twice_is_idempotent(states in prop::collection::vec(0u8..6, 0..10)) {
        let mut inv = ContainerInventory::new(ServerId::new());
        let make = |states: &[u8]| snap(states.iter().enumerate().map(|(i, s)| {
            let state = match s {
                0 => ContainerState::Running,
                1 => ContainerState::Created,
                2 => ContainerState::Paused,
                3 => ContainerState::Restarting,
                4 => ContainerState::exited(1, false).unwrap(),
                _ => ContainerState::Dead,
            };
            obs(u8::try_from(i).unwrap() + 1, &format!("c{i}"), state)
        }).collect());
        inv.observe(make(&states), t0()).unwrap();
        inv.pull_events();
        inv.observe(make(&states), t0() + SignedDuration::from_secs(2)).unwrap();
        prop_assert!(!inv.has_pending_events());
    }
}

// --- The Docker access of a server ---------------------------------------------------------

fn sftp() -> Access {
    Access::Sftp {
        port: Port::SSH,
        user: Username::new("deploy").unwrap(),
        auth: SshAuth::PrivateKey {
            path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
            passphrase: None,
        },
        host_key: None,
        jump: None,
    }
}

fn docker(transport: DockerTransport) -> Access {
    Access::Docker {
        transport,
        monitoring: MonitoringMode::OnDemand,
    }
}

fn register(accesses: Vec<Access>) -> Result<Server, DomainError> {
    Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("web01.example.com").unwrap(),
        accesses,
        vec![],
        t0(),
    )
}

#[test]
fn monitoring_mode_is_a_business_method() {
    let socket = SocketPath::standard();
    let mut server = register(vec![
        sftp(),
        docker(DockerTransport::SftpCredentials { socket }),
    ])
    .unwrap();
    server.pull_events();
    assert_eq!(
        server.container_monitoring(),
        Some(MonitoringMode::OnDemand)
    );
    server
        .set_container_monitoring(MonitoringMode::Always, t0())
        .unwrap();
    server
        .set_container_monitoring(MonitoringMode::Always, t0())
        .unwrap();
    let events = container_events(server.pull_events());
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        ContainerEvent::ContainerMonitoringChanged {
            from: MonitoringMode::OnDemand,
            to: MonitoringMode::Always,
            ..
        }
    ));
    let mut plain = register(vec![sftp()]).unwrap();
    assert!(matches!(
        plain.set_container_monitoring(MonitoringMode::Off, t0()),
        Err(DomainError::AccessNotFound("docker"))
    ));
}

#[test]
fn sftp_credentials_are_resolved_and_protected() {
    let socket = SocketPath::standard();
    assert!(
        register(vec![docker(DockerTransport::SftpCredentials {
            socket: socket.clone()
        })])
        .is_err(),
        "needs the SFTP access"
    );
    let mut server = register(vec![
        sftp(),
        docker(DockerTransport::SftpCredentials {
            socket: socket.clone(),
        }),
    ])
    .unwrap();
    let Some(DockerTransport::Ssh { user, port, .. }) = server.docker_endpoint() else {
        panic!("ssh expected")
    };
    assert_eq!(user.as_str(), "deploy");
    assert_eq!(port, Port::SSH);
    let err = server.remove_access(AccessKind::Sftp, 0, t0()).unwrap_err();
    assert!(matches!(err, DomainError::AccessRequiredBy { .. }));
    // Docker is not a backup resource and travels through SSH.
    assert!(!AccessKind::Docker.supports_files() && !AccessKind::Docker.supports_databases());
    assert_eq!(
        server.access(AccessKind::Docker).unwrap().transit(),
        Some(TransitChannel::Ssh)
    );
    let local = docker(DockerTransport::Local { socket });
    assert_eq!(local.transit(), None);
    let secret = SecretRef::new("arka/x/docker/password").unwrap();
    let own = docker(DockerTransport::Ssh {
        port: Port::SSH,
        user: Username::new("root").unwrap(),
        auth: SshAuth::Password(secret),
        host_key: None,
        socket: SocketPath::standard(),
    });
    assert_eq!(own.port(), Some(Port::SSH));
}
