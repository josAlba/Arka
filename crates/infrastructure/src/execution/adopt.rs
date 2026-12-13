//! Adoption of a version file that was delivered but never cataloged.
//!
//! The pipeline delivers the zip to its destination in `Storing` (with its `.sha256`) and
//! only then records the [`BackupVersion`] in `Cataloging`. If the process dies between both
//! steps, the run is left `Running` in `Storing` or `Cataloging` and the zip is in the repository with no
//! row in the registry: retention never sees it, the UI never lists it and nothing would ever
//! delete it.
//!
//! At start-up, for such a run, [`ZipVersionAdopter`] looks in the plan folder for a `.zip`
//! that is not in the registry and whose `manifest.json` names the run:
//!
//! - **Adopt** it when the archive is coherent: every entry passes its CRC and the SHA-256 of
//!   the file equals its `.sha256` sidecar. The version is recorded from the manifest
//!   (contents, sizes, creation date) and the run ends `Succeeded`, exactly as if the process
//!   had not stopped.
//! - **Discard** it (delete the zip and its sidecar) when it is not coherent: it is the output
//!   of this very run, never a cataloged version, and Cleanup would have removed it. The app
//!   records the discard in the activity log.
//!
//! A deduplicated version (ADR-013) is adopted the same way through its repository: its
//! **tree** in the primary destination, if its `.sha256` matches and every chunk it names is
//! indexed ([`DedupRepositories::adopt`]); a tree that cannot be confirmed is **left in the
//! destination** (never deleted: the local cache may be incomplete), reported and not adopted.
//!
//! Adopting is the safer choice: the file was verified before the commit and is verified
//! again here, so recording it loses nothing, while deleting a good copy would throw away the
//! only result of a finished backup. Zips that name another run are never touched.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::AppError;
use arka_application::execution::breakdown::file_type_breakdown;
use arka_application::ports::{Clock, DestinationStore, StoreError, VersionRepository};
use arka_application::storage::dedup::{DedupRepositories, TreeAdoption};
use arka_application::storage::ports::DestinationRepository;
use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::execution::{BackupRun, RunPhase, RunState};
use arka_domain::shared::{ByteSize, Sha256, VersionId};
use arka_domain::tasks::SourceKind;
use arka_engines::NoProgress;
use arka_engines::archive;
use async_trait::async_trait;
use serde_json::Value;

use crate::repository::{VolumeDestination, native_join};

/// Biggest `manifest.json` read (a manifest lists every entry of the zip).
const MAX_MANIFEST: u64 = 64 * 1024 * 1024;

/// What the adopter did for an interrupted run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdoptOutcome {
    /// Nothing to adopt (the run did not reach the commit).
    Nothing,
    /// The version was already in the registry (the process died right after recording it).
    AlreadyRecorded { version: VersionId, size: ByteSize },
    /// The committed file was verified and recorded now.
    Adopted {
        version: VersionId,
        file: RepositoryPath,
        size: ByteSize,
    },
    /// The committed file was not coherent and was deleted.
    Discarded {
        file: RepositoryPath,
        reason: String,
    },
    /// The committed file could not be confirmed and was left in the destination.
    Unconfirmed {
        file: RepositoryPath,
        reason: String,
    },
}

/// Recovers the version of a run interrupted between the commit and the registry.
#[async_trait]
pub trait VersionAdopter: Send + Sync {
    async fn adopt(&self, run: &BackupRun) -> Result<AdoptOutcome, AppError>;
}

/// [`VersionAdopter`] over the repository of the *Este Mac* destination.
pub struct ZipVersionAdopter {
    store: Arc<VolumeDestination>,
    versions: Arc<dyn VersionRepository>,
    clock: Arc<dyn Clock>,
    /// The repositories of the deduplicated plans and their destinations.
    dedup: Option<(Arc<dyn DedupRepositories>, Arc<dyn DestinationRepository>)>,
}

impl ZipVersionAdopter {
    #[must_use]
    pub fn new(
        store: Arc<VolumeDestination>,
        versions: Arc<dyn VersionRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            store,
            versions,
            clock,
            dedup: None,
        }
    }

    /// Also adopts the trees of the deduplicated plans (in their primary destination).
    #[must_use]
    pub fn with_dedup(
        mut self,
        dedup: Arc<dyn DedupRepositories>,
        destinations: Arc<dyn DestinationRepository>,
    ) -> Self {
        self.dedup = Some((dedup, destinations));
        self
    }

    /// The tree of an interrupted deduplicated run.
    async fn adopt_tree(
        &self,
        run: &BackupRun,
        known: &HashSet<String>,
    ) -> Result<AdoptOutcome, AppError> {
        let Some((dedup, destinations)) = &self.dedup else {
            return Ok(AdoptOutcome::Nothing);
        };
        let plan = run.plan();
        let primary = plan.targets().primary().destination();
        let Some(destination) = destinations.get(primary).await?.filter(|d| !d.is_removed()) else {
            return Ok(AdoptOutcome::Nothing);
        };
        let found = match dedup
            .adopt(&destination, plan.repo_subdir().as_str(), run.id(), known)
            .await
        {
            Ok(found) => found,
            Err(e) => {
                tracing::warn!(run_id = %run.id(), error = %e, "the tree of the run was not looked for");
                return Ok(AdoptOutcome::Nothing);
            }
        };
        match found {
            TreeAdoption::Nothing => Ok(AdoptOutcome::Nothing),
            TreeAdoption::Unconfirmed { file, reason } => {
                tracing::warn!(run_id = %run.id(), file = %file, reason, "uncataloged tree left unconfirmed");
                Ok(AdoptOutcome::Unconfirmed { file, reason })
            }
            TreeAdoption::Coherent(tree) => {
                let now = self.clock.now();
                let stats = tree.stats;
                let mut version = BackupVersion::record_delivered(
                    NewVersion {
                        id: VersionId::new(),
                        plan: plan.plan_id(),
                        server: plan.server_id(),
                        run: run.id(),
                        kind: plan.source().kind(),
                        created_at: tree.created_at.unwrap_or(now),
                        file: tree.file.clone(),
                        original_size: stats.logical_bytes(),
                        stored_size: stats.new_stored_bytes(),
                        sha256: tree.sha256.clone(),
                        contents: ContentsSummary::Files {
                            files: tree.files,
                            directories: tree.directories,
                            breakdown: Vec::new(),
                        },
                        warnings: tree.warnings,
                        dedup: Some(stats),
                    },
                    destination.id(),
                    (stats.new_stored_bytes(), tree.stored_sha256),
                    now,
                );
                if let Some(key) = tree.key {
                    version.seal_copy(destination.id(), Some(key))?;
                }
                self.versions.save(&mut version).await?;
                tracing::info!(run_id = %run.id(), file = %tree.file, version_id = %version.id(), "uncataloged tree adopted");
                Ok(AdoptOutcome::Adopted {
                    version: version.id(),
                    file: tree.file,
                    size: stats.new_stored_bytes(),
                })
            }
        }
    }
}

/// A committed zip of the run, with its parsed manifest.
struct Candidate {
    path: PathBuf,
    name: String,
    manifest: Value,
}

/// The uncataloged `.zip` files of `dir` whose manifest names `run`.
fn find_candidate(dir: &Path, known: &HashSet<String>, run: &str) -> Option<Candidate> {
    let read = std::fs::read_dir(dir).ok()?;
    let mut names: Vec<String> = read
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            Path::new(n)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                && !known.contains(n)
        })
        .collect();
    // Newest first (the names are timestamps).
    names.sort_unstable_by(|a, b| b.cmp(a));
    names.into_iter().find_map(|name| {
        let path = dir.join(&name);
        let bytes = archive::read_entry(&path, "manifest.json", MAX_MANIFEST).ok()?;
        let manifest: Value = serde_json::from_slice(&bytes).ok()?;
        (manifest["run_id"].as_str() == Some(run)).then_some(Candidate {
            path,
            name,
            manifest,
        })
    })
}

/// Checks the archive (CRC of every entry) and its sidecar. `Ok(sha, size)` or the reason.
fn check(path: &Path) -> Result<(String, u64), String> {
    let verified = archive::verify(path, &NoProgress).map_err(|e| e.to_string())?;
    match archive::read_sha256_sidecar(path) {
        Some(hex) if hex == verified.sha256_hex => Ok((verified.sha256_hex, verified.file_size)),
        Some(_) => Err("el SHA-256 no coincide con su fichero .sha256".to_owned()),
        None => Err("falta su fichero .sha256".to_owned()),
    }
}

pub(crate) fn u64_of(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// The contents summary written in the manifest (SDD §12.2).
pub(crate) fn contents(kind: SourceKind, manifest: &Value) -> (ContentsSummary, u32) {
    let source = &manifest["source"];
    match kind {
        SourceKind::Database => (
            ContentsSummary::Database {
                tables: u32::try_from(u64_of(&source["tables"])).unwrap_or(u32::MAX),
                rows: u64_of(&source["rows"]),
                excluded_data: source["excluded_data"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| t.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
                server_version: source["server_version"]
                    .as_str()
                    .map(str::to_owned)
                    .filter(|v| !v.trim().is_empty()),
                // The per-table sizes are not in the manifest.
                breakdown: Vec::new(),
            },
            0,
        ),
        SourceKind::Files => {
            let entries: Vec<(String, u64)> = manifest["entries"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|e| {
                            let path = e["path"].as_str()?.strip_prefix("files/")?;
                            Some((path.to_owned(), u64_of(&e["size"])))
                        })
                        .collect()
                })
                .unwrap_or_default();
            (
                ContentsSummary::Files {
                    files: u64_of(&source["files"]),
                    directories: u64_of(&source["directories"]),
                    breakdown: file_type_breakdown(entries.iter().map(|(p, b)| (p.as_str(), *b))),
                },
                u32::try_from(u64_of(&source["warnings"])).unwrap_or(u32::MAX),
            )
        }
    }
}

#[async_trait]
impl VersionAdopter for ZipVersionAdopter {
    async fn adopt(&self, run: &BackupRun) -> Result<AdoptOutcome, AppError> {
        // Only a run that reached `Storing` may have delivered a file.
        if run.state() != RunState::Running
            || !matches!(
                run.current_phase(),
                Some(RunPhase::Storing | RunPhase::Cataloging)
            )
        {
            return Ok(AdoptOutcome::Nothing);
        }
        let plan = run.plan();
        let versions = self.versions.list_by_plan(plan.plan_id()).await?;
        if let Some(v) = versions.iter().find(|v| v.run_id() == run.id()) {
            return Ok(AdoptOutcome::AlreadyRecorded {
                version: v.id(),
                size: v.stored_size(),
            });
        }
        let known: HashSet<String> = versions
            .iter()
            .map(|v| v.file().file_name().to_owned())
            .collect();
        if plan.options().format().is_dedup() {
            return self.adopt_tree(run, &known).await;
        }
        let dir = native_join(&self.store.config().root, plan.repo_subdir().as_str());
        let run_id = run.id().to_string();
        let found = tokio::task::spawn_blocking(move || {
            let candidate = find_candidate(&dir, &known, &run_id)?;
            let checked = check(&candidate.path);
            Some((candidate, checked))
        })
        .await
        .map_err(|e| AppError::Internal(format!("adoption task failed: {e}")))?;
        let Some((candidate, checked)) = found else {
            return Ok(AdoptOutcome::Nothing);
        };
        let file = RepositoryPath::in_subdir(plan.repo_subdir(), &candidate.name)?;
        let (hex, size) = match checked {
            Ok(ok) => ok,
            Err(reason) => {
                tracing::warn!(run_id = %run.id(), file = %file, reason, "uncataloged version discarded");
                match self.store.delete(&file).await {
                    Ok(()) | Err(StoreError::NotFound(_)) => {}
                    Err(e) => tracing::warn!(file = %file, error = %e, "file not deleted"),
                }
                return Ok(AdoptOutcome::Discarded { file, reason });
            }
        };
        let manifest = &candidate.manifest;
        let kind = plan.source().kind();
        let (contents, warnings) = contents(kind, manifest);
        let created_at = manifest["created_at"]
            .as_str()
            .and_then(|t| arka_time::parse(t).ok())
            .unwrap_or_else(|| self.clock.now());
        let mut version = BackupVersion::record(
            NewVersion {
                id: VersionId::new(),
                plan: plan.plan_id(),
                server: plan.server_id(),
                run: run.id(),
                kind,
                created_at,
                file: file.clone(),
                original_size: ByteSize::new(u64_of(&manifest["original_size"])),
                stored_size: ByteSize::new(size),
                sha256: Sha256::new(&hex)?,
                contents,
                warnings,
                dedup: None,
            },
            self.clock.now(),
        );
        self.versions.save(&mut version).await?;
        tracing::info!(run_id = %run.id(), file = %file, version_id = %version.id(), "uncataloged version adopted");
        Ok(AdoptOutcome::Adopted {
            version: version.id(),
            file,
            size: ByteSize::new(size),
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_time::Timestamp;
    use std::time::Duration;

    use arka_application::ports::{
        ArchiveOptions, Archiver, RunRepository, TransferContext, VersionRepository,
    };
    use arka_application::testing::{TestEnv, mysql_access};
    use arka_domain::shared::RunId;
    use arka_domain::tasks::{BackupPlan, RetentionPolicy};
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::compression::ZipArchiver;
    use crate::execution::{ExecutorDeps, ExecutorLimits, TokioRunExecutor};
    use crate::repository::{LocalStaging, LocalStorage, StoreConfig};

    struct Fixture {
        env: TestEnv,
        _dir: tempfile::TempDir,
        store: Arc<VolumeDestination>,
        plan: BackupPlan,
        executor: TokioRunExecutor,
    }

    fn fixture() -> Fixture {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan_with(
            &server,
            "shop",
            RetentionPolicy::basic(),
            arka_domain::tasks::BackupOptions::default(),
        );
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(LocalStorage::new(
            StoreConfig::new(dir.path().join("ArkaBackups"))
                .with_staging(dir.path().join("staging")),
        ));
        let store = Arc::new(VolumeDestination::new(storage.clone()));
        let executor = TokioRunExecutor::new(
            ExecutorDeps {
                runs: env.runs.clone(),
                staging: Arc::new(LocalStaging::new(storage)),
                destination: store.clone(),
                clock: env.clock.clone(),
            },
            ExecutorLimits::default(),
        );
        executor.set_adopter(Arc::new(ZipVersionAdopter::new(
            store.clone(),
            env.versions.clone(),
            env.clock.clone(),
        )));
        Fixture {
            env,
            _dir: dir,
            store,
            plan,
            executor,
        }
    }

    /// A run that died in `Cataloging`, as the pipeline leaves it right after the commit.
    async fn interrupted_run(f: &Fixture) -> RunId {
        let id = f.env.queue_run(&f.plan);
        let mut run = f.env.run(id);
        let now = f.env.clock.now();
        run.start(now).unwrap();
        for phase in [
            RunPhase::Preparing,
            RunPhase::Extracting,
            RunPhase::Compressing,
            RunPhase::Verifying,
            RunPhase::Storing,
        ] {
            run.begin_phase(phase, now).unwrap();
            run.complete_phase(phase, ByteSize::new(10), 1, now)
                .unwrap();
        }
        run.begin_phase(RunPhase::Cataloging, now).unwrap();
        f.env.runs.save(&mut run).await.unwrap();
        id
    }

    /// Writes a committed version of `run` (zip + manifest + sidecar), as the pipeline does.
    async fn committed_zip(f: &Fixture, run: RunId, name: &str) -> PathBuf {
        let file = RepositoryPath::in_subdir(f.plan.repo_subdir(), name).unwrap();
        let path = f.store.absolute(&file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let archiver = ZipArchiver::new();
        let mut writer = archiver
            .begin(
                &path,
                &ArchiveOptions {
                    method: arka_domain::tasks::CompressionMethod::Deflate,
                    level: arka_domain::tasks::CompressionLevel::default(),
                },
            )
            .await
            .unwrap();
        writer
            .add_bytes("db/shop.sql", b"CREATE TABLE t (id INT);\n".to_vec())
            .await
            .unwrap();
        let manifest = serde_json::json!({
            "format": "arka-backup",
            "run_id": run.to_string(),
            "created_at": "2026-11-26T03:15:00Z",
            "source": {
                "engine": "mysql", "server_version": "8.4.3", "database": "shop",
                "tables": 1, "rows": 0, "excluded_data": []
            },
            "original_size": 25,
            "entries": [{ "path": "db/shop.sql", "size": 25 }]
        });
        writer
            .add_bytes("manifest.json", serde_json::to_vec(&manifest).unwrap())
            .await
            .unwrap();
        writer.finish().await.unwrap();
        let ctx = TransferContext::detached(CancellationToken::new());
        let verified = archiver.verify(&path, &ctx).await.unwrap();
        arka_engines::archive::write_sha256_sidecar(&path, verified.sha256.as_str()).unwrap();
        path
    }

    /// Before: the run was marked `Failed (Interrupted)` and the zip stayed in the folder
    /// forever, outside the registry and the retention.
    #[tokio::test]
    async fn a_committed_but_uncataloged_zip_is_adopted() {
        let f = fixture();
        let run = interrupted_run(&f).await;
        let path = committed_zip(&f, run, "2026-11-26_031500.zip").await;

        let recovery = f.executor.recover_interrupted().await.unwrap();
        assert_eq!(recovery.adopted.len(), 1, "{recovery:?}");
        assert!(recovery.discarded.is_empty());

        let stored = f.env.run(run);
        assert_eq!(stored.state(), RunState::Succeeded);
        let version = f.env.version(stored.produced_version().unwrap());
        assert_eq!(version.run_id(), run);
        assert_eq!(version.file().file_name(), "2026-11-26_031500.zip");
        assert_eq!(
            version.stored_size().bytes(),
            std::fs::metadata(&path).unwrap().len()
        );
        assert_eq!(version.original_size().bytes(), 25);
        assert_eq!(
            arka_time::format_rfc3339(version.created_at()),
            "2026-11-26T03:15:00+00:00"
        );
        assert!(matches!(
            version.contents(),
            ContentsSummary::Database { tables: 1, .. }
        ));
        assert!(path.exists(), "the adopted file stays");
        assert!(f.executor.shutdown(Duration::from_secs(1)).await);
    }

    /// The process died right after the delivery, before `Storing` was recorded as done.
    #[tokio::test]
    async fn a_zip_delivered_while_storing_is_adopted() {
        let f = fixture();
        let id = f.env.queue_run(&f.plan);
        let mut run = f.env.run(id);
        let now = f.env.clock.now();
        run.start(now).unwrap();
        for phase in [
            RunPhase::Preparing,
            RunPhase::Extracting,
            RunPhase::Compressing,
            RunPhase::Verifying,
        ] {
            run.begin_phase(phase, now).unwrap();
            run.complete_phase(phase, ByteSize::new(10), 1, now)
                .unwrap();
        }
        run.begin_phase(RunPhase::Storing, now).unwrap();
        f.env.runs.save(&mut run).await.unwrap();
        committed_zip(&f, id, "2026-11-26_031500.zip").await;

        let recovery = f.executor.recover_interrupted().await.unwrap();
        assert_eq!(recovery.adopted.len(), 1, "{recovery:?}");
        let stored = f.env.run(id);
        assert_eq!(stored.state(), RunState::Succeeded);
        assert!(stored.phase_completed(RunPhase::Storing));
        assert!(stored.phase_completed(RunPhase::Cataloging));
    }

    #[tokio::test]
    async fn an_incoherent_zip_is_discarded_and_the_run_fails() {
        let f = fixture();
        let run = interrupted_run(&f).await;
        let path = committed_zip(&f, run, "2026-11-26_031500.zip").await;
        arka_engines::archive::write_sha256_sidecar(&path, &"0".repeat(64)).unwrap();

        let recovery = f.executor.recover_interrupted().await.unwrap();
        assert!(recovery.adopted.is_empty());
        assert_eq!(recovery.discarded.len(), 1, "{recovery:?}");
        assert!(!path.exists(), "deleted");
        let stored = f.env.run(run);
        assert_eq!(stored.state(), RunState::Failed);
        assert_eq!(stored.error().unwrap().code().as_str(), "Interrupted");
        assert!(f.env.versions.all().is_empty());
    }

    #[tokio::test]
    async fn zips_of_other_runs_are_never_touched() {
        let f = fixture();
        let run = interrupted_run(&f).await;
        let other = committed_zip(&f, RunId::new(), "2026-11-25_031500.zip").await;

        let recovery = f.executor.recover_interrupted().await.unwrap();
        assert!(recovery.adopted.is_empty() && recovery.discarded.is_empty());
        assert!(other.exists());
        assert_eq!(f.env.run(run).state(), RunState::Failed);
    }

    /// The process died after recording the version but before closing the run.
    #[tokio::test]
    async fn an_already_recorded_version_closes_the_run() {
        let f = fixture();
        let run = interrupted_run(&f).await;
        committed_zip(&f, run, "2026-11-26_031500.zip").await;
        let adopter =
            ZipVersionAdopter::new(f.store.clone(), f.env.versions.clone(), f.env.clock.clone());
        let first = adopter.adopt(&f.env.run(run)).await.unwrap();
        let AdoptOutcome::Adopted { version, .. } = first else {
            panic!("{first:?}");
        };
        let recovery = f.executor.recover_interrupted().await.unwrap();
        assert_eq!(recovery.adopted.len(), 1);
        assert_eq!(f.env.run(run).produced_version(), Some(version));
        assert_eq!(
            VersionRepository::list_by_plan(&*f.env.versions, f.plan.id())
                .await
                .unwrap()
                .len(),
            1
        );
    }

    /// A deduplicated run that died after its tree was committed: the tree is adopted
    /// through its repository (ADR-013 §3).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_committed_tree_of_an_incremental_plan_is_adopted() {
        use arka_application::ports::{
            IndexBackup, IndexFile, IndexFileKind, IndexFileStatus, IndexMeta, PlanRepository,
        };
        use arka_application::storage::dedup::{DedupRepositories, DedupWriteRequest};
        use arka_application::storage::objects::LockOwner;
        use arka_application::storage::testing::MemoryDestinations;
        use arka_domain::shared::VersionFormat;
        use arka_domain::storage::{Destination, DestinationName};
        use arka_domain::tasks::FullReadInterval;

        let env = TestEnv::new();
        let server = env.seed_server(
            "web-01",
            vec![arka_application::testing::sftp_access(Some(
                arka_application::testing::FINGERPRINT,
            ))],
        );
        let plan = env.seed_files_plan(&server, "/var/www");
        let mut stored = env.plan(plan.id());
        let options = stored
            .options()
            .clone()
            .with_format(VersionFormat::Dedup, Some(FullReadInterval::DEFAULT))
            .unwrap();
        stored.change_options(options, env.clock.now()).unwrap();
        PlanRepository::save(&*env.plans, &mut stored)
            .await
            .unwrap();
        let plan = env.plan(plan.id());

        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(LocalStorage::new(
            StoreConfig::new(dir.path().join("ArkaBackups"))
                .with_staging(dir.path().join("staging")),
        ));
        let store = Arc::new(VolumeDestination::new(storage.clone()));
        let registry = Arc::new(crate::destinations::DestinationRegistry::new(
            store.clone(),
            Arc::new(crate::destinations::StaticVolumeWatcher::new()),
            env.secrets.clone(),
        ));
        let dedup: Arc<dyn DedupRepositories> = Arc::new(crate::dedup::DedupService::new(
            crate::dedup::DedupServiceDeps {
                stores: registry,
                destination_locks: Arc::new(crate::scheduling::DestinationLocks::default()),
                repository_locks: Arc::new(crate::destinations::ObjectLocks),
                owner: LockOwner {
                    install_id: "test".into(),
                    host: "Mac".into(),
                },
                cache_root: dir.path().join("dedup"),
                destination_keys: None,
                keys: Arc::new(crate::dedup::KeychainDedupKeys::new(env.secrets.clone())),
                clock: env.clock.clone(),
            },
        ));
        let executor = TokioRunExecutor::new(
            ExecutorDeps {
                runs: env.runs.clone(),
                staging: Arc::new(LocalStaging::new(storage)),
                destination: store.clone(),
                clock: env.clock.clone(),
            },
            ExecutorLimits::default(),
        );
        executor.set_adopter(Arc::new(
            ZipVersionAdopter::new(store.clone(), env.versions.clone(), env.clock.clone())
                .with_dedup(
                    dedup.clone(),
                    Arc::new(MemoryDestinations::new(env.outbox.clone())),
                ),
        ));

        // The run, left in Cataloging, and the tree it committed.
        let f = Fixture {
            env,
            _dir: dir,
            store,
            plan,
            executor,
        };
        let run = interrupted_run(&f).await;
        let this_mac =
            Destination::this_mac(DestinationName::new("Este Mac").unwrap(), Timestamp::now());
        let mut writer = dedup
            .begin_write(
                &this_mac,
                DedupWriteRequest {
                    run,
                    plan: f.plan.id(),
                    previous: None,
                    staging: f._dir.path().join("staging").join("w"),
                    cancel: CancellationToken::new(),
                },
            )
            .await
            .unwrap();
        let mut row = IndexFile::new("index.php", IndexFileKind::File, IndexFileStatus::Stored);
        row.size = 4;
        let ctx = TransferContext::detached(CancellationToken::new());
        writer
            .add_file(
                row,
                None,
                Box::new(futures::io::Cursor::new(b"hola".to_vec())),
                &ctx,
            )
            .await
            .unwrap();
        writer.finish_packs(&ctx).await.unwrap();
        let target =
            RepositoryPath::in_subdir(f.plan.repo_subdir(), "2026-11-26_031500.tree.zst").unwrap();
        let meta = IndexMeta {
            backup: IndexBackup {
                version_id: VersionId::new().to_string(),
                run_id: run.to_string(),
                created_at: Some(f.env.clock.now()),
                kind: "files".into(),
                format_version: 3,
                ..IndexBackup::default()
            },
            ..IndexMeta::default()
        };
        writer.commit(meta, &target, &ctx).await.unwrap();

        let recovery = f.executor.recover_interrupted().await.unwrap();
        assert_eq!(recovery.adopted.len(), 1, "{recovery:?}");
        let stored = f.env.run(run);
        assert_eq!(stored.state(), RunState::Succeeded);
        let version = f.env.version(stored.produced_version().unwrap());
        assert_eq!(version.format(), VersionFormat::Dedup);
        assert_eq!(version.file(), &target);
        assert_eq!(version.dedup().unwrap().files_read(), 1);
        assert!(f.executor.shutdown(Duration::from_secs(1)).await);
    }
}
