//! A files plan in incremental deduplicated mode (ADR-013 §9) through the pipeline, with a
//! scripted repository: the phases, the change detection, the copies delivered in the run, the
//! errors of the repository, and a cancellation in every phase that never leaves a version
//! and always cleans the write up.

use arka_time::SignedDuration;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_domain::catalog::{DedupStats, DedupStatsParts, RepositoryPath};
use arka_domain::execution::{RunPhase, RunState};
use arka_domain::services::{LocalIdentity, PreviousFile};
use arka_domain::shared::{ByteSize, DedupKeyId, DestinationId, Sha256, VersionFormat};
use arka_domain::tasks::{BackupPlan, FullReadInterval, PlanTarget, PlanTargets};
use async_trait::async_trait;
use futures::executor::block_on;
use futures::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

use super::RunOutcome;
use crate::ops::ports::RepositoryScan;
use crate::ports::{
    ArchiveEntries, ArchiveError, IndexFile, IndexMeta, PlanRepository, StoreError, TransferContext,
};
use crate::storage::dedup::{
    AddedFile, CommittedVersion, DedupCleanup, DedupOpenError, DedupRepositories,
    DedupWriteRequest, DedupWriter, ReplicateError, ReplicateRequest, ReplicatedCopy, TreeAdoption,
    TreeCheck, WriteStats,
};
use crate::storage::ports::DestinationRepository;
use crate::storage::testing::StorageFakes;
use crate::testing::{FINGERPRINT, TestEnv, sftp_access};

const KEY: DedupKeyId = DedupKeyId::from_bytes([4; 8]);

/// Where the scripted repository cancels the run (or fails).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Begin,
    AddFile,
    FinishPacks,
    Verify,
    Commit,
}

#[derive(Default)]
struct Script {
    cancel_at: Option<Stage>,
    refuse: Option<DedupOpenError>,
    fail_commit: bool,
    /// The copy to another destination fails with this error.
    replicate_error: Option<ReplicateError>,
    /// Rows of the previous tree (path → size, mtime).
    previous: HashMap<String, PreviousFile>,
}

#[derive(Default)]
struct Record {
    begun: Vec<DedupWriteRequest>,
    read: Vec<String>,
    reused: Vec<String>,
    entries: Vec<String>,
    committed: Vec<RepositoryPath>,
    /// `(from, to, tree)` of every copy to another destination.
    replicated: Vec<(DestinationId, DestinationId, RepositoryPath)>,
    metas: Vec<IndexMeta>,
}

#[derive(Default)]
struct Repo {
    script: Mutex<Script>,
    record: Arc<Mutex<Record>>,
    cleanups: Arc<AtomicUsize>,
}

struct Cleanup(Arc<AtomicUsize>);

#[async_trait]
impl DedupCleanup for Cleanup {
    async fn cleanup(&self) -> u32 {
        self.0.fetch_add(1, Ordering::SeqCst);
        0
    }
}

struct Writer {
    /// The key of the primary when it encrypts (the tree is stored as `.age`).
    seal: Option<arka_domain::storage::KeyId>,
    cancel: CancellationToken,
    cancel_at: Option<Stage>,
    fail_commit: bool,
    previous: HashMap<String, PreviousFile>,
    record: Arc<Mutex<Record>>,
    cleanups: Arc<AtomicUsize>,
    stats: WriteStats,
}

impl Writer {
    fn stage(&self, stage: Stage) -> bool {
        if self.cancel_at == Some(stage) {
            self.cancel.cancel();
            return true;
        }
        false
    }
}

#[async_trait]
impl DedupWriter for Writer {
    fn key(&self) -> DedupKeyId {
        KEY
    }
    fn previous(&self, path: &str) -> Option<PreviousFile> {
        self.previous.get(path).copied()
    }
    fn cleanup(&self) -> Arc<dyn DedupCleanup> {
        Arc::new(Cleanup(self.cleanups.clone()))
    }
    fn stats(&self) -> WriteStats {
        self.stats
    }
    async fn add_file(
        &mut self,
        row: IndexFile,
        _local: Option<LocalIdentity>,
        mut data: Box<dyn AsyncRead + Unpin + Send>,
        _ctx: &TransferContext,
    ) -> Result<AddedFile, ArchiveError> {
        if self.stage(Stage::AddFile) {
            return Err(ArchiveError::Cancelled);
        }
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes)
            .await
            .map_err(|e| ArchiveError::Io(e.to_string()))?;
        self.stats.files_read += 1;
        self.stats.read_bytes += bytes.len() as u64;
        self.stats.logical_bytes += bytes.len() as u64;
        self.record.lock().unwrap().read.push(row.path);
        Ok(AddedFile {
            size: bytes.len() as u64,
            sha256: "0".repeat(64),
            chunks: 1,
            new_chunks: 1,
        })
    }
    async fn reuse(
        &mut self,
        row: IndexFile,
        _local: Option<LocalIdentity>,
    ) -> Result<(), StoreError> {
        self.stats.files_reused += 1;
        self.stats.logical_bytes += row.size;
        self.record.lock().unwrap().reused.push(row.path);
        Ok(())
    }
    async fn add_entry(&mut self, row: IndexFile) -> Result<(), StoreError> {
        self.record.lock().unwrap().entries.push(row.path);
        Ok(())
    }
    async fn finish_packs(&mut self, _ctx: &TransferContext) -> Result<(), StoreError> {
        if self.stage(Stage::FinishPacks) {
            return Err(StoreError::Io("cancelled".into()));
        }
        self.stats.uploaded_bytes = 100;
        self.stats.packs = 1;
        Ok(())
    }
    async fn verify(&mut self) -> Result<TreeCheck, StoreError> {
        self.stage(Stage::Verify);
        Ok(TreeCheck {
            files: self.stats.files_read + self.stats.files_reused,
            chunks: 3,
        })
    }
    async fn commit(
        self: Box<Self>,
        meta: IndexMeta,
        target: &RepositoryPath,
        _ctx: &TransferContext,
    ) -> Result<CommittedVersion, StoreError> {
        self.stage(Stage::Commit);
        if self.fail_commit {
            return Err(StoreError::Denied("no".into()));
        }
        let mut record = self.record.lock().unwrap();
        record.committed.push(target.clone());
        record.metas.push(meta);
        Ok(CommittedVersion {
            file: if self.seal.is_some() {
                target.sealed()
            } else {
                target.clone()
            },
            tree_size: ByteSize::new(50),
            sha256: Sha256::new("a".repeat(64)).unwrap(),
            stored_sha256: Sha256::new(if self.seal.is_some() { "b" } else { "a" }.repeat(64))
                .unwrap(),
            key: self.seal.clone(),
            stats: DedupStats::new(DedupStatsParts {
                logical_bytes: ByteSize::new(self.stats.logical_bytes),
                new_raw_bytes: ByteSize::new(self.stats.read_bytes),
                new_stored_bytes: ByteSize::new(150),
                reused_bytes: ByteSize::ZERO,
                files_read: self.stats.files_read,
                files_reused: self.stats.files_reused,
                chunks_total: 3,
                chunks_new: 1,
                key: KEY,
                parent: None,
            })
            .unwrap(),
        })
    }
}

#[async_trait]
impl DedupRepositories for Repo {
    async fn begin_write(
        &self,
        destination: &arka_domain::storage::Destination,
        request: DedupWriteRequest,
    ) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
        let script = self.script.lock().unwrap();
        if let Some(e) = &script.refuse {
            return Err(e.clone());
        }
        let cancel = request.cancel.clone();
        self.record.lock().unwrap().begun.push(request);
        if script.cancel_at == Some(Stage::Begin) {
            cancel.cancel();
            return Err(DedupOpenError::Cancelled);
        }
        Ok(Box::new(Writer {
            seal: destination.encryption().map(|e| e.key.clone()),
            cancel,
            cancel_at: script.cancel_at,
            fail_commit: script.fail_commit,
            previous: script.previous.clone(),
            record: self.record.clone(),
            cleanups: self.cleanups.clone(),
            stats: WriteStats::default(),
        }))
    }
    async fn open_version(
        &self,
        _destination: &arka_domain::storage::Destination,
        _tree: &RepositoryPath,
        _sha256: &Sha256,
        _ctx: &TransferContext,
    ) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
        Err(ArchiveError::Io("not in these tests".into()))
    }
    async fn adopt(
        &self,
        _destination: &arka_domain::storage::Destination,
        _folder: &str,
        _run: arka_domain::shared::RunId,
        _known: &std::collections::HashSet<String>,
    ) -> Result<TreeAdoption, StoreError> {
        Ok(TreeAdoption::Nothing)
    }
    async fn scan(
        &self,
        _destination: &arka_domain::storage::Destination,
        _folders: &[String],
    ) -> Result<RepositoryScan, StoreError> {
        Ok(RepositoryScan::default())
    }
    async fn replicate(
        &self,
        from: &arka_domain::storage::Destination,
        to: &arka_domain::storage::Destination,
        request: ReplicateRequest,
        _ctx: &TransferContext,
    ) -> Result<ReplicatedCopy, ReplicateError> {
        if let Some(e) = self.script.lock().unwrap().replicate_error.clone() {
            return Err(e);
        }
        self.record
            .lock()
            .unwrap()
            .replicated
            .push((from.id(), to.id(), request.tree.clone()));
        Ok(ReplicatedCopy {
            file: request.tree,
            stored_size: ByteSize::new(4096),
            stored_sha256: request.sha256,
            key: None,
            chunks_sent: 1,
            chunks_present: 2,
            pack_bytes_sent: 3000,
            already_there: false,
        })
    }
}

fn versions_of(lab: &Lab) -> Vec<arka_domain::catalog::BackupVersion> {
    block_on(crate::ports::VersionRepository::list_by_plan(
        &*lab.env.versions,
        lab.plan.id(),
    ))
    .unwrap()
}

struct Lab {
    env: TestEnv,
    fakes: StorageFakes,
    plan: BackupPlan,
    repo: Arc<Repo>,
}

fn lab() -> Lab {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![sftp_access(Some(FINGERPRINT))]);
    env.secrets.insert("arka/web-01/sftp", "pw");
    let plan = env.seed_files_plan(&server, "/var/www");
    let mut stored = env.plan(plan.id());
    let options = stored
        .options()
        .clone()
        .with_format(VersionFormat::Dedup, Some(FullReadInterval::DEFAULT))
        .unwrap();
    stored.change_options(options, env.clock.now()).unwrap();
    block_on(PlanRepository::save(&*env.plans, &mut stored)).unwrap();
    env.files
        .add_file("/var/www/index.php", b"<?php echo 'hola';");
    env.files
        .add_file("/var/www/assets/app.js", b"console.log(1)");
    env.files.add_file("/var/www/assets/app.css", b"body{}");
    let fakes = StorageFakes::new(&env);
    Lab {
        plan: env.plan(plan.id()),
        env,
        fakes,
        repo: Arc::new(Repo::default()),
    }
}

impl Lab {
    fn execute(&self, cancel: CancellationToken) -> (arka_domain::shared::RunId, RunOutcome) {
        let id = self.env.queue_run(&self.plan);
        let pipeline = self
            .env
            .pipeline()
            .with_storage(self.fakes.ctx.clone())
            .with_dedup(self.repo.clone());
        (id, block_on(pipeline.execute(id, cancel)).unwrap())
    }

    fn record(&self) -> std::sync::MutexGuard<'_, Record> {
        self.repo.record.lock().unwrap()
    }
}

#[test]
fn a_dedup_plan_writes_a_tree_and_records_its_statistics() {
    let lab = lab();
    let (run, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("{outcome:?}");
    };
    let v = lab.env.version(version);
    assert_eq!(v.format(), VersionFormat::Dedup);
    assert!(v.file().as_str().ends_with(".tree.zst"), "{}", v.file());
    let stats = v.dedup().unwrap();
    assert_eq!(stats.files_read(), 3);
    assert_eq!(v.stored_size(), ByteSize::new(150));
    assert!(v.copy(lab.fakes.this_mac()).unwrap().state().is_available());
    let record = lab.record();
    assert_eq!(record.read.len(), 3);
    assert!(
        record.entries.contains(&"assets".to_owned()),
        "{:?}",
        record.entries
    );
    assert_eq!(record.committed, vec![v.file().clone()]);
    // The tree is an index of format 3 with the phases of the run.
    let meta = &record.metas[0];
    assert_eq!(meta.backup.format_version, 3);
    assert_eq!(meta.backup.run_id, run.to_string());
    assert!(meta.phases.iter().any(|p| p.phase == "verifying"));
    // The phases of a zip, in order.
    let phases: Vec<RunPhase> = lab
        .env
        .run(run)
        .phases()
        .iter()
        .map(|p| p.phase())
        .collect();
    assert_eq!(
        phases,
        vec![
            RunPhase::Preparing,
            RunPhase::Extracting,
            RunPhase::Compressing,
            RunPhase::Verifying,
            RunPhase::Storing,
            RunPhase::Cataloging,
            RunPhase::Retention,
            RunPhase::Cleanup,
        ]
    );
    // The write never left anything to undo, and its cleanup ran (it does nothing then).
    assert!(lab.repo.cleanups.load(Ordering::SeqCst) <= 1);
}

#[test]
fn unchanged_files_are_reused_and_the_previous_tree_is_named() {
    let lab = lab();
    let (_, first) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version: first, .. } = first else {
        panic!("{first:?}");
    };
    // The previous tree says `index.php` and `app.css` did not change.
    let listed = lab.env.clock.now() - SignedDuration::from_hours(24);
    for path in [
        "/var/www/index.php",
        "/var/www/assets/app.js",
        "/var/www/assets/app.css",
    ] {
        lab.env.files.set_modified(path, listed);
    }
    let old = |size| PreviousFile {
        stored: true,
        size: ByteSize::new(size),
        mtime: Some(listed),
        local: None,
        whole_seconds: false,
        key: KEY,
        chunks_lost: false,
    };
    {
        let mut script = lab.repo.script.lock().unwrap();
        script.previous.insert("index.php".into(), old(18));
        script.previous.insert("assets/app.css".into(), old(6));
        // Another size: read again.
        script.previous.insert("assets/app.js".into(), old(1));
    }
    lab.record().read.clear();
    let (_, second) = lab.execute(CancellationToken::new());
    assert!(matches!(second, RunOutcome::Succeeded { .. }), "{second:?}");
    let record = lab.record();
    assert_eq!(record.read, vec!["assets/app.js".to_owned()]);
    let mut reused = record.reused.clone();
    reused.sort();
    assert_eq!(reused, vec!["assets/app.css", "index.php"]);
    let request = record.begun.last().unwrap();
    assert_eq!(
        request.previous.as_ref().map(|(id, _)| *id),
        Some(first),
        "the tree of the last version is the previous one"
    );
}

/// A plan with *Este Mac* as primary and a pen drive as copy.
fn lab_with_copy() -> (
    Lab,
    arka_domain::storage::Destination,
    Arc<crate::storage::testing::FakeCopyStore>,
) {
    let lab = lab();
    let (usb, usb_store) = lab.fakes.seed_usb(&lab.env, "Pendrive", "1234-ABCD");
    let mut stored = lab.env.plan(lab.plan.id());
    stored
        .change_targets(
            PlanTargets::new(vec![
                PlanTarget::primary(lab.fakes.this_mac()),
                PlanTarget::copy(usb.id()),
            ])
            .unwrap(),
            lab.env.clock.now(),
        )
        .unwrap();
    block_on(PlanRepository::save(&*lab.env.plans, &mut stored)).unwrap();
    let lab = Lab {
        plan: lab.env.plan(lab.plan.id()),
        ..lab
    };
    (lab, usb, usb_store)
}

#[test]
fn the_copies_of_a_dedup_version_are_delivered_in_the_run() {
    let (lab, usb, usb_store) = lab_with_copy();
    let (_, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("{outcome:?}");
    };
    let v = lab.env.version(version);
    let copy = v.copy(usb.id()).unwrap();
    assert!(copy.state().is_available(), "{copy:?}");
    assert_eq!(
        copy.stored_size(),
        Some(ByteSize::new(4096)),
        "what it added"
    );
    let record = lab.record();
    assert_eq!(
        record.replicated,
        vec![(lab.fakes.this_mac(), usb.id(), v.file().clone())],
        "from the primary, the tree just committed"
    );
    assert!(usb_store.zips().is_empty(), "no zip written to the copy");
}

#[test]
fn a_dedup_copy_waits_when_its_destination_is_away_or_busy_and_fails_when_it_refuses() {
    // Unplugged: pending, nothing tried.
    let (lab, usb, usb_store) = lab_with_copy();
    usb_store.unplug();
    let (_, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(
        lab.env
            .version(version)
            .copy(usb.id())
            .unwrap()
            .state()
            .is_pending()
    );
    assert!(lab.record().replicated.is_empty());

    // Busy (another writer holds it): pending, the run still succeeds.
    let (lab, usb, _) = lab_with_copy();
    lab.repo.script.lock().unwrap().replicate_error = Some(ReplicateError::Busy);
    let (_, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert!(
        lab.env
            .version(version)
            .copy(usb.id())
            .unwrap()
            .state()
            .is_pending()
    );

    // Refused (credentials): failed, the run still succeeds.
    let (lab, usb, _) = lab_with_copy();
    lab.repo.script.lock().unwrap().replicate_error = Some(ReplicateError::Target(
        DedupOpenError::Store(StoreError::Denied("nope".into())),
    ));
    let (_, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("{outcome:?}");
    };
    let v = lab.env.version(version);
    let copy = v.copy(usb.id()).unwrap();
    assert!(
        matches!(copy.state(), arka_domain::catalog::CopyState::Failed { .. }),
        "{copy:?}"
    );
}

#[test]
fn an_encrypted_primary_keeps_the_tree_encrypted_and_its_copy_sealed() {
    let lab = lab();
    let id = lab.fakes.this_mac();
    let mut mac = block_on(DestinationRepository::get(&*lab.fakes.destinations, id))
        .unwrap()
        .unwrap();
    mac.enable_encryption(
        arka_domain::storage::AgeRecipient::new(
            "age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq",
        )
        .unwrap(),
        arka_domain::storage::KeyId::new("k1").unwrap(),
        Vec::new(),
        lab.env.clock.now(),
    )
    .unwrap();
    block_on(DestinationRepository::save(
        &*lab.fakes.destinations,
        &mut mac,
    ))
    .unwrap();
    let (_, outcome) = lab.execute(CancellationToken::new());
    let RunOutcome::Succeeded { version, .. } = outcome else {
        panic!("{outcome:?}");
    };
    let v = lab.env.version(version);
    let copy = v.copy(id).unwrap();
    assert!(copy.is_sealed(), "the copy of the primary is the `.age`");
    assert!(copy.state().is_available());
    assert_eq!(v.copy_file(id).as_str(), format!("{}.age", v.file()));
    assert_eq!(
        v.sha256().as_str(),
        "a".repeat(64),
        "the version: the clear tree"
    );
    assert_eq!(
        copy.sha256().map(|s| s.as_str().to_owned()),
        Some("b".repeat(64)),
        "the copy: the tree as stored"
    );
}

#[test]
fn repository_errors_fail_the_run_with_a_clear_message() {
    for (error, code) in [
        (
            DedupOpenError::InUse("Mac antiguo".into()),
            "RepositoryInUse",
        ),
        (
            DedupOpenError::EncryptionChanged(true),
            "DedupEncryptionChanged",
        ),
        (DedupOpenError::KeyLocked, "DedupKeyMissing"),
        (DedupOpenError::Format("2".into()), "RepositoryFormat"),
    ] {
        let lab = lab();
        lab.repo.script.lock().unwrap().refuse = Some(error);
        let (_, outcome) = lab.execute(CancellationToken::new());
        let RunOutcome::Failed(e) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(e.code().as_str(), code);
        assert!(versions_of(&lab).is_empty());
    }
    // A commit that fails: no version, and the write is cleaned up.
    let lab = lab();
    lab.repo.script.lock().unwrap().fail_commit = true;
    let (_, outcome) = lab.execute(CancellationToken::new());
    assert!(matches!(outcome, RunOutcome::Failed(_)), "{outcome:?}");
    assert!(versions_of(&lab).is_empty());
    assert!(lab.repo.cleanups.load(Ordering::SeqCst) >= 1);
}

#[test]
fn a_cancellation_in_every_phase_leaves_no_version_and_cleans_up() {
    for stage in [
        Stage::Begin,
        Stage::AddFile,
        Stage::FinishPacks,
        Stage::Verify,
    ] {
        let lab = lab();
        lab.repo.script.lock().unwrap().cancel_at = Some(stage);
        let (run, outcome) = lab.execute(CancellationToken::new());
        assert_eq!(outcome, RunOutcome::Cancelled, "{stage:?}");
        assert_eq!(lab.env.run(run).state(), RunState::Cancelled);
        assert!(versions_of(&lab).is_empty(), "{stage:?}");
        assert!(lab.record().committed.is_empty(), "{stage:?}");
        if stage != Stage::Begin {
            assert!(
                lab.repo.cleanups.load(Ordering::SeqCst) >= 1,
                "{stage:?}: the write is cleaned up"
            );
        }
        assert!(
            lab.env.store.staging_is_empty(),
            "{stage:?}: staging removed"
        );
    }
    // Once the commit started, the version is kept.
    let lab = lab();
    lab.repo.script.lock().unwrap().cancel_at = Some(Stage::Commit);
    let (_, outcome) = lab.execute(CancellationToken::new());
    assert!(
        matches!(outcome, RunOutcome::Succeeded { .. }),
        "{outcome:?}"
    );
    assert_eq!(versions_of(&lab).len(), 1);
}
