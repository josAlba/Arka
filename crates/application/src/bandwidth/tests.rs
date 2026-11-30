#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use arka_domain::inventory::{Access, Host, ServerBandwidth};
use arka_domain::shared::{BandwidthPolicy, DestinationId, ServerId};
use arka_domain::storage::{Destination, DestinationKind, DestinationLocation, DestinationName};
use arka_domain::tasks::RemotePath;
use futures::executor::block_on;

use super::commands::{SetDestinationBandwidth, SetGlobalBandwidth, SetServerBandwidth};
use super::dto::{BandwidthPolicyDto, BandwidthWindowDto};
use super::ports::{BandwidthSettingsStore, MemoryBandwidthSettings};
use super::queries::GetBandwidth;
use super::{BandwidthContext, load_limits, register_commands, register_queries};
use crate::bus::{CommandBus, QueryBus};
use crate::ops::testing::RecordingActivity;
use crate::ports::{BandwidthDirection, BandwidthGovernor, BandwidthScope, Throttle};
use crate::storage::ports::DestinationRepository;
use crate::storage::testing::MemoryDestinations;
use crate::testing::{TestEnv, mysql_access, sftp_access};

/// Remembers the policies it was given.
#[derive(Default)]
struct RecordingGovernor {
    general: Mutex<Option<BandwidthPolicy>>,
    destinations: Mutex<Vec<(DestinationId, Option<BandwidthPolicy>)>>,
    servers: Mutex<Vec<(ServerId, Option<ServerBandwidth>)>>,
}

impl BandwidthGovernor for RecordingGovernor {
    fn throttle(
        &self,
        _scopes: &[BandwidthScope],
        _direction: BandwidthDirection,
    ) -> Option<Arc<dyn Throttle>> {
        None
    }

    fn set_general(&self, policy: Option<BandwidthPolicy>) {
        *self.general.lock().unwrap() = policy;
    }

    fn set_destination(&self, destination: DestinationId, policy: Option<BandwidthPolicy>) {
        self.destinations
            .lock()
            .unwrap()
            .push((destination, policy));
    }

    fn set_server(&self, server: ServerId, bandwidth: Option<ServerBandwidth>) {
        self.servers.lock().unwrap().push((server, bandwidth));
    }

    fn limit_now(&self, scopes: &[BandwidthScope], direction: BandwidthDirection) -> Option<u64> {
        let general = self.general.lock().unwrap().clone()?;
        (scopes.contains(&BandwidthScope::General) && direction == BandwidthDirection::Upload)
            .then(|| general.upload().map(|r| r.bytes_per_sec()))
            .flatten()
    }
}

struct Fixture {
    env: TestEnv,
    governor: Arc<RecordingGovernor>,
    settings: Arc<MemoryBandwidthSettings>,
    destinations: Arc<MemoryDestinations>,
    activity: Arc<RecordingActivity>,
}

impl Fixture {
    fn new() -> Self {
        let env = TestEnv::new();
        let destinations = Arc::new(MemoryDestinations::new(env.outbox.clone()));
        Self {
            env,
            governor: Arc::default(),
            settings: Arc::default(),
            destinations,
            activity: Arc::default(),
        }
    }

    fn ctx(&self) -> BandwidthContext {
        BandwidthContext {
            governor: self.governor.clone(),
            settings: self.settings.clone(),
            destinations: self.destinations.clone(),
            activity: self.activity.clone(),
        }
    }

    fn commands(&self) -> CommandBus {
        register_commands(
            CommandBus::builder_without_transactions(),
            &self.env.ctx,
            &self.ctx(),
        )
        .build()
    }

    fn queries(&self) -> QueryBus {
        register_queries(QueryBus::builder(), &self.env.ctx, &self.ctx()).build()
    }

    fn nas(&self) -> Destination {
        let mut d = Destination::add(
            DestinationId::new(),
            DestinationName::new("NAS oficina").unwrap(),
            DestinationKind::Sftp,
            DestinationLocation::Remote {
                host: Host::parse("nas.local").unwrap(),
                access: sftp_access(None),
                root: RemotePath::new("/backups").unwrap(),
            },
            self.env.clock.now(),
        )
        .unwrap();
        d.pull_events();
        self.destinations.insert(d.clone());
        d
    }
}

fn office_hours() -> BandwidthPolicyDto {
    BandwidthPolicyDto {
        upload: None,
        download: None,
        windows: vec![BandwidthWindowDto {
            days: 0b001_1111,
            from: "08:00".into(),
            to: "20:00".into(),
            upload: Some(1_000_000),
            download: None,
        }],
    }
}

fn flat_upload(bps: u64) -> BandwidthPolicyDto {
    BandwidthPolicyDto {
        upload: Some(bps),
        ..Default::default()
    }
}

#[test]
fn the_general_limit_is_stored_applied_and_logged() {
    let f = Fixture::new();
    block_on(f.commands().dispatch(SetGlobalBandwidth {
        policy: Some(flat_upload(2_000_000)),
    }))
    .unwrap();
    let stored = block_on(f.settings.general()).unwrap().unwrap();
    assert_eq!(stored.upload().unwrap().bytes_per_sec(), 2_000_000);
    assert_eq!(f.governor.general.lock().unwrap().as_ref(), Some(&stored));
    assert_eq!(f.activity.keys(), vec!["settings.bandwidthChanged"]);
    // The same again changes nothing.
    block_on(f.commands().dispatch(SetGlobalBandwidth {
        policy: Some(flat_upload(2_000_000)),
    }))
    .unwrap();
    assert_eq!(f.activity.keys().len(), 1);
    // A policy without any rate removes it.
    block_on(f.commands().dispatch(SetGlobalBandwidth {
        policy: Some(BandwidthPolicyDto::default()),
    }))
    .unwrap();
    assert_eq!(block_on(f.settings.general()).unwrap(), None);
    assert_eq!(*f.governor.general.lock().unwrap(), None);
    let read = block_on(f.queries().ask(GetBandwidth {})).unwrap();
    assert_eq!(read.general, None);
}

#[test]
fn invalid_policies_are_rejected() {
    let f = Fixture::new();
    let err = block_on(f.commands().dispatch(SetGlobalBandwidth {
        policy: Some(flat_upload(10)),
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");
    let mut bad = office_hours();
    bad.windows[0].to = "08:00".into();
    let err = block_on(
        f.commands()
            .dispatch(SetGlobalBandwidth { policy: Some(bad) }),
    )
    .unwrap_err();
    assert_eq!(err.code(), "validation");
}

#[test]
fn a_network_destination_gets_a_limit_and_this_mac_does_not() {
    let f = Fixture::new();
    let nas = f.nas();
    block_on(f.commands().dispatch(SetDestinationBandwidth {
        destination_id: nas.id().to_string(),
        policy: Some(office_hours()),
    }))
    .unwrap();
    let saved = block_on(f.destinations.get(nas.id())).unwrap().unwrap();
    assert!(saved.bandwidth().is_some());
    assert_eq!(f.governor.destinations.lock().unwrap().len(), 1);
    assert_eq!(f.env.events_named("DestinationBandwidthChanged"), 1);

    let mac = arka_domain::storage::THIS_MAC_DESTINATION;
    let err = block_on(f.commands().dispatch(SetDestinationBandwidth {
        destination_id: mac.to_string(),
        policy: Some(flat_upload(1_000_000)),
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");

    let read = block_on(f.queries().ask(GetBandwidth {})).unwrap();
    let row = read
        .destinations
        .iter()
        .find(|d| d.destination_id == nas.id().to_string())
        .unwrap();
    assert!(row.limitable);
    assert_eq!(row.policy, Some(office_hours()));
    assert!(read.destinations.iter().any(|d| !d.limitable));
}

#[test]
fn a_server_limit_says_whether_it_applies_to_databases() {
    let f = Fixture::new();
    let server = f
        .env
        .seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
    block_on(f.commands().dispatch(SetServerBandwidth {
        server_id: server.id().to_string(),
        policy: Some(flat_upload(1_000_000)),
        apply_to_databases: true,
    }))
    .unwrap();
    let b = f.env.server(server.id()).bandwidth().cloned().unwrap();
    assert!(b.applies_to_databases());
    assert_eq!(f.env.events_named("ServerBandwidthChanged"), 1);
    let read = block_on(f.queries().ask(GetBandwidth {})).unwrap();
    assert!(read.servers[0].apply_to_databases);
    // Removing it.
    block_on(f.commands().dispatch(SetServerBandwidth {
        server_id: server.id().to_string(),
        policy: None,
        apply_to_databases: false,
    }))
    .unwrap();
    assert_eq!(f.env.server(server.id()).bandwidth(), None);
    assert_eq!(f.governor.servers.lock().unwrap().last().unwrap().1, None);

    let mac = f.env.seed_server("Este Mac", vec![Access::local()]);
    let err = block_on(f.commands().dispatch(SetServerBandwidth {
        server_id: mac.id().to_string(),
        policy: Some(flat_upload(1_000_000)),
        apply_to_databases: false,
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");
}

#[test]
fn the_stored_limits_are_loaded_at_start() {
    let f = Fixture::new();
    let mut nas = f.nas();
    nas.set_bandwidth(
        Some(BandwidthPolicy::try_from(&flat_upload(1_000_000)).unwrap()),
        f.env.clock.now(),
    )
    .unwrap();
    block_on(f.destinations.save(&mut nas)).unwrap();
    block_on(f.settings.set_general(Some(
        BandwidthPolicy::try_from(&flat_upload(5_000_000)).unwrap(),
    )))
    .unwrap();
    block_on(load_limits(
        &*f.governor,
        &*f.settings,
        &*f.env.servers,
        &*f.destinations,
    ))
    .unwrap();
    assert!(f.governor.general.lock().unwrap().is_some());
    assert!(
        f.governor
            .destinations
            .lock()
            .unwrap()
            .iter()
            .any(|(id, p)| *id == nas.id() && p.is_some())
    );
    let read = block_on(f.queries().ask(GetBandwidth {})).unwrap();
    assert_eq!(read.general_now.upload, Some(5_000_000));
}
