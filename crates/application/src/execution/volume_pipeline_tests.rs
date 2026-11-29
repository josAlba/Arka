//! A Docker volume as a files source (RF-58): the real mount point is read through the SSH
//! login of the Docker access, and the containers paused for the copy are always resumed and
//! audited, also when the copy fails or is cancelled.

use std::sync::{Arc, Mutex};

use arka_domain::DomainEvent;
use arka_domain::containers::{ActionOutcome, ContainerAction, ContainerEvent};
use arka_domain::execution::RunPhase;
use arka_domain::inventory::{
    Access, DockerTransport, HostKeyFingerprint, MonitoringMode, Port, SecretRef, SocketPath,
    SshAuth, Username,
};
use arka_domain::shared::RunId;
use arka_domain::tasks::BackupPlan;
use async_trait::async_trait;
use futures::executor::block_on;
use pretty_assertions::assert_eq;
use tokio_util::sync::CancellationToken;

use super::{BackoffPolicy, BackupPipeline, PipelineDeps, RunOutcome};
use crate::containers::testing::MemoryInventoryRepository;
use crate::error::AppError;
use crate::ports::{
    ConnectorError, ConnectorErrorKind, ConnectorRegistry, DockerVolumeInfo, DockerVolumes,
    ResolvedAccess, VolumeUserInfo,
};
use crate::testing::{FINGERPRINT, TestEnv};

const ID_DB: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ID_WEB: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ID_OLD: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const MOUNT: &str = "/srv/docker/volumes/shop_data/_data";

/// Records every call; `fail_pause` makes pausing that container fail.
#[derive(Default)]
struct FakeVolumes {
    calls: Mutex<Vec<(String, bool)>>,
    accesses: Mutex<Vec<String>>,
    fail_pause: Mutex<Option<String>>,
    /// Pausing this container times out (it may have been paused anyway).
    pause_times_out: Mutex<Option<String>>,
    /// Pausing this container panics (a bug in a connector).
    pause_panics: Mutex<Option<String>>,
    missing: Mutex<bool>,
}

impl FakeVolumes {
    fn calls(&self) -> Vec<(String, bool)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl DockerVolumes for FakeVolumes {
    async fn list(&self, conn: &ResolvedAccess) -> Result<Vec<DockerVolumeInfo>, ConnectorError> {
        Ok(vec![self.locate(conn, "shop_data").await?])
    }

    async fn locate(
        &self,
        conn: &ResolvedAccess,
        name: &str,
    ) -> Result<DockerVolumeInfo, ConnectorError> {
        self.accesses
            .lock()
            .unwrap()
            .push(conn.kind().as_str().to_owned());
        if *self.missing.lock().unwrap() {
            return Err(ConnectorError::new(
                ConnectorErrorKind::NotFound,
                format!("volume {name} does not exist"),
            ));
        }
        let user = |id: &str, name: &str, state: &str| VolumeUserInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            state: state.to_owned(),
        };
        Ok(DockerVolumeInfo {
            name: name.to_owned(),
            driver: "local".to_owned(),
            mountpoint: MOUNT.to_owned(),
            users: vec![
                user(ID_DB, "shop-db", "running"),
                user(ID_WEB, "shop-web", "running"),
                user(ID_OLD, "old-job", "exited"),
            ],
        })
    }

    async fn set_paused(
        &self,
        _conn: &ResolvedAccess,
        container_id: &str,
        paused: bool,
    ) -> Result<(), ConnectorError> {
        self.calls
            .lock()
            .unwrap()
            .push((container_id.to_owned(), paused));
        if paused && self.fail_pause.lock().unwrap().as_deref() == Some(container_id) {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Protocol,
                "cannot pause container",
            ));
        }
        let panics = paused && self.pause_panics.lock().unwrap().as_deref() == Some(container_id);
        assert!(!panics, "connector bug while pausing");
        if paused && self.pause_times_out.lock().unwrap().as_deref() == Some(container_id) {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Timeout,
                "docker: POST /containers/pause timed out",
            ));
        }
        Ok(())
    }
}

fn docker_access() -> Access {
    Access::Docker {
        transport: DockerTransport::Ssh {
            port: Port::SSH,
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/web-01/docker").unwrap()),
            host_key: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
            socket: SocketPath::standard(),
        },
        monitoring: MonitoringMode::Off,
    }
}

struct Lab {
    env: TestEnv,
    plan: BackupPlan,
    volumes: Arc<FakeVolumes>,
    audit: Arc<MemoryInventoryRepository>,
}

fn lab(pause: bool) -> Lab {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![docker_access()]);
    env.secrets.insert("arka/web-01/docker", "pw");
    let plan = env.seed_volume_plan(&server, "shop_data", pause);
    env.files
        .add_file(&format!("{MOUNT}/uploads/a.jpg"), b"jpeg bytes");
    env.files
        .add_file(&format!("{MOUNT}/uploads/b.jpg"), b"more");
    env.files
        .add_file("/var/lib/docker/volumes/shop_data/_data/stale.txt", b"x");
    let audit = Arc::new(MemoryInventoryRepository::new(env.outbox.clone()));
    Lab {
        env,
        plan,
        volumes: Arc::new(FakeVolumes::default()),
        audit,
    }
}

impl Lab {
    fn pipeline(&self) -> BackupPipeline {
        let connectors = ConnectorRegistry::new()
            .with_dumper(self.env.dumper.clone())
            .with_file_source(self.env.files.clone())
            .with_docker_volumes(self.volumes.clone());
        BackupPipeline::new(PipelineDeps {
            runs: self.env.runs.clone(),
            versions: self.env.versions.clone(),
            outbox: self.env.outbox.clone(),
            secrets: self.env.secrets.clone(),
            connectors: Arc::new(connectors),
            archiver: self.env.archiver.clone(),
            staging: self.env.store.clone(),
            destination: self.env.store.clone(),
            clock: self.env.clock.clone(),
            sleeper: self.env.sleeper.clone(),
            calendar: self.env.ctx.calendar.clone(),
            progress: self.env.progress.clone(),
            power: self.env.power.clone(),
            backoff: BackoffPolicy::default(),
        })
        .with_container_audit(self.audit.clone())
    }

    fn execute(&self, cancel: CancellationToken) -> (RunId, Result<RunOutcome, AppError>) {
        let id = self.env.queue_run(&self.plan);
        (id, block_on(self.pipeline().execute(id, cancel)))
    }

    /// `(container, action, done)` of every `ContainerActionPerformed` in the outbox.
    fn audited(&self) -> Vec<(String, ContainerAction, bool)> {
        self.env
            .outbox
            .events()
            .into_iter()
            .filter_map(|e| match e {
                DomainEvent::Containers(ContainerEvent::ContainerActionPerformed {
                    name,
                    action,
                    outcome,
                    ..
                }) => Some((name.to_string(), action, outcome == ActionOutcome::Done)),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn the_real_mount_point_is_read_over_the_ssh_login_of_docker() {
    let lab = lab(false);
    let (_, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version, .. } = outcome.unwrap() else {
        panic!("the copy succeeds");
    };
    // Located through the Docker access; read through its login as SFTP.
    assert_eq!(*lab.volumes.accesses.lock().unwrap(), vec!["docker"]);
    let v = lab
        .env
        .versions
        .all()
        .into_iter()
        .find(|v| v.id() == version)
        .unwrap();
    let arka_domain::catalog::ContentsSummary::Files { files, .. } = v.contents() else {
        panic!("a files version");
    };
    assert_eq!(
        *files, 2,
        "the files of the real mount point, not the default one"
    );
    assert!(
        lab.volumes.calls().is_empty(),
        "nothing paused without the option"
    );
    assert!(lab.audited().is_empty());
}

#[test]
fn running_containers_are_paused_and_always_resumed() {
    let lab = lab(true);
    let (_, outcome) = lab.execute(CancellationToken::new());
    assert!(matches!(outcome.unwrap(), RunOutcome::Succeeded { .. }));
    // Only the running users; resumed after the copy.
    assert_eq!(
        lab.volumes.calls(),
        vec![
            (ID_DB.to_owned(), true),
            (ID_WEB.to_owned(), true),
            (ID_DB.to_owned(), false),
            (ID_WEB.to_owned(), false),
        ]
    );
    assert_eq!(
        lab.audited(),
        vec![
            ("shop-db".to_owned(), ContainerAction::Pause, true),
            ("shop-web".to_owned(), ContainerAction::Pause, true),
            ("shop-db".to_owned(), ContainerAction::Unpause, true),
            ("shop-web".to_owned(), ContainerAction::Unpause, true),
        ]
    );
}

#[test]
fn a_failed_copy_still_resumes_the_containers() {
    let lab = lab(true);
    lab.env.files.fail_in_listing(ConnectorError::new(
        ConnectorErrorKind::Protocol,
        "unexpected packet",
    ));
    let (_, outcome) = lab.execute(CancellationToken::new());
    assert!(matches!(outcome.unwrap(), RunOutcome::Failed(_)));
    let calls = lab.volumes.calls();
    for id in [ID_DB, ID_WEB] {
        let paused = calls.iter().filter(|c| c.0 == id && c.1).count();
        let resumed = calls.iter().filter(|c| c.0 == id && !c.1).count();
        assert_eq!(paused, resumed, "{id} resumed as many times as paused");
        assert!(paused >= 1);
    }
}

#[test]
fn a_container_that_cannot_be_paused_resumes_the_others() {
    let lab = lab(true);
    *lab.volumes.fail_pause.lock().unwrap() = Some(ID_WEB.to_owned());
    let (_, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Failed(error) = outcome.unwrap() else {
        panic!("the run fails");
    };
    assert_eq!(error.code().to_string(), "ContainerPauseFailed");
    let calls = lab.volumes.calls();
    let db_paused = calls.iter().filter(|c| c.0 == ID_DB && c.1).count();
    let db_resumed = calls.iter().filter(|c| c.0 == ID_DB && !c.1).count();
    assert_eq!(db_paused, db_resumed, "shop-db never stays paused");
    assert!(
        !calls.iter().any(|c| c.0 == ID_WEB && !c.1),
        "never paused, never resumed"
    );
    assert!(
        lab.audited()
            .iter()
            .any(|(name, action, done)| name == "shop-web"
                && *action == ContainerAction::Pause
                && !done),
        "the failed pause is audited"
    );
}

#[test]
fn a_pause_that_times_out_is_resumed_as_a_precaution() {
    let lab = lab(true);
    *lab.volumes.pause_times_out.lock().unwrap() = Some(ID_WEB.to_owned());
    let (_, outcome) = lab.execute(CancellationToken::new());
    assert!(matches!(outcome.unwrap(), RunOutcome::Failed(_)));
    let calls = lab.volumes.calls();
    let web_paused = calls.iter().filter(|c| c.0 == ID_WEB && c.1).count();
    let web_resumed = calls.iter().filter(|c| c.0 == ID_WEB && !c.1).count();
    assert!(web_paused >= 1);
    assert_eq!(
        web_paused, web_resumed,
        "an unanswered pause may have paused it: always resumed"
    );
}

#[test]
fn a_panic_still_resumes_the_paused_containers() {
    let lab = lab(true);
    *lab.volumes.pause_panics.lock().unwrap() = Some(ID_WEB.to_owned());
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lab.execute(CancellationToken::new())
    }));
    assert!(caught.is_err(), "the panic reaches the executor");
    let calls = lab.volumes.calls();
    assert!(
        calls.contains(&(ID_DB.to_owned(), false)),
        "shop-db, paused before the panic, is resumed"
    );
}

#[test]
fn a_cancelled_copy_resumes_the_containers() {
    for phase in [RunPhase::Preparing, RunPhase::Extracting] {
        let lab = lab(true);
        let token = CancellationToken::new();
        lab.env.runs.cancel_on_phase(phase, token.clone());
        let (_, outcome) = lab.execute(token);
        assert_eq!(
            outcome.unwrap(),
            RunOutcome::Cancelled,
            "cancelled in {phase}"
        );
        let calls = lab.volumes.calls();
        let paused = calls.iter().filter(|c| c.1).count();
        let resumed = calls.iter().filter(|c| !c.1).count();
        assert_eq!(
            paused, resumed,
            "everything resumed when cancelled in {phase}"
        );
    }
}

#[test]
fn a_missing_volume_fails_without_pausing() {
    let lab = lab(true);
    *lab.volumes.missing.lock().unwrap() = true;
    let (_, outcome) = lab.execute(CancellationToken::new());
    assert!(matches!(outcome.unwrap(), RunOutcome::Failed(_)));
    assert!(lab.volumes.calls().is_empty());
}
