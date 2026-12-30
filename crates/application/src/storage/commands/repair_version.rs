//! `RepairVersion` ("Reparar" a version, SDD §10.8): looks again for its missing and damaged
//! copies and, for the ones still bad, asks the synchronizer to write them again from
//! another destination that has the version. When no sound copy is left anywhere it says so
//! and touches nothing: the user decides (a new copy, or going on without that version).

use std::collections::BTreeMap;
use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::catalog::{BackupVersion, VersionCopy};
use arka_domain::shared::{DestinationId, VersionId};
use arka_domain::storage::Destination;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::dto::VersionStatusDto;
use crate::error::AppError;
use crate::ops::commands::VerifyVersionHandler;
use crate::storage::StorageContext;
use crate::storage::support::is_connected;
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RepairVersion {
    pub version_id: String,
}

/// What the repair of a version did. The lists are names of destinations.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VersionRepairDto {
    pub version_id: String,
    pub status: VersionStatusDto,
    /// The file was there again, with its SHA-256: nothing had to be written.
    pub recovered: Vec<String>,
    /// Being written again from another copy.
    pub queued: Vec<String>,
    /// Will be written again once their destination is connected.
    pub waiting: Vec<String>,
    /// Bad copies that could not be looked at (their destination does not answer or cannot be
    /// read), with nothing to write them from: they may still be sound.
    pub unreachable: Vec<String>,
    /// Bad copies in destinations the task no longer uses: not written again.
    pub not_targets: Vec<String>,
    /// The only sound copies are encrypted and locked: unlock one of these to go on.
    pub locked_sources: Vec<String>,
    /// The sound copies are in these destinations, not connected now: the bad ones are
    /// written again when one of them is back.
    pub away_sources: Vec<String>,
    /// No sound copy is left in any destination: this version cannot be repaired.
    pub unrecoverable: bool,
}

impl Command for RepairVersion {
    type Output = VersionRepairDto;
    const NAME: &'static str = "RepairVersion";
    /// File I/O (it hashes what it finds): not inside a database transaction.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct RepairVersionHandler {
    ctx: StorageContext,
    verify: Arc<VerifyVersionHandler>,
}

impl RepairVersionHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext, verify: Arc<VerifyVersionHandler>) -> Self {
        Self {
            ctx: ctx.clone(),
            verify,
        }
    }

    /// The destinations of the copies of `version`, removed ones aside.
    async fn destinations(
        &self,
        version: &BackupVersion,
    ) -> Result<BTreeMap<DestinationId, Destination>, AppError> {
        let mut out = BTreeMap::new();
        for copy in version.copies() {
            if let Some(d) = self.ctx.destinations.get(copy.destination()).await?
                && !d.is_removed()
            {
                out.insert(d.id(), d);
            }
        }
        Ok(out)
    }

    /// The names of the sources when none can be read now: the ones encrypted and locked and
    /// the ones not connected. Both empty as soon as one is readable.
    async fn blocked_sources(
        &self,
        version: &BackupVersion,
        destinations: &BTreeMap<DestinationId, Destination>,
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        let (mut locked, mut away) = (Vec::new(), Vec::new());
        for copy in version.copies().iter().filter(|c| c.state().is_available()) {
            let Some(d) = destinations.get(&copy.destination()) else {
                continue;
            };
            let store = match self.ctx.stores.store(d).await {
                Ok(store) if store.status().await.is_ok_and(|s| s.mounted) => store,
                _ => {
                    away.push(d.name().to_string());
                    continue;
                }
            };
            if !copy.is_sealed() || self.ctx.keys.identity(d, &*store).await?.is_some() {
                return Ok((Vec::new(), Vec::new()));
            }
            locked.push(d.name().to_string());
        }
        Ok((locked, away))
    }
}

/// The destinations of the copies that need a repair.
fn damaged(version: &BackupVersion) -> Vec<DestinationId> {
    version
        .copies()
        .iter()
        .filter(|c| c.state().needs_repair())
        .map(VersionCopy::destination)
        .collect()
}

#[async_trait]
impl CommandHandler<RepairVersion> for RepairVersionHandler {
    async fn handle(&self, cmd: RepairVersion) -> Result<VersionRepairDto, AppError> {
        let before = load_version(&*self.ctx.versions, parse_id(&cmd.version_id)?).await?;
        if before.status().is_deleted() {
            return Err(DomainError::VersionDeleted.into());
        }
        // 1. The file may be back (a folder moved and restored, a repaired disk).
        let (version, looked_at) = self.verify.recheck_damaged(&self.ctx, &before).await?;
        let destinations = self.destinations(&version).await?;
        let name = |id: &DestinationId| {
            destinations
                .get(id)
                .map_or_else(|| id.to_string(), |d| d.name().to_string())
        };
        let bad = damaged(&version);
        let mut out = VersionRepairDto {
            version_id: version.id().to_string(),
            status: VersionStatusDto::from(&version.status()),
            recovered: damaged(&before)
                .iter()
                .filter(|id| !bad.contains(id))
                .map(name)
                .collect(),
            queued: Vec::new(),
            waiting: Vec::new(),
            unreachable: Vec::new(),
            not_targets: Vec::new(),
            locked_sources: Vec::new(),
            away_sources: Vec::new(),
            unrecoverable: false,
        };
        // 2. The others, from a destination that has it.
        let has_source = version
            .copies()
            .iter()
            .any(|c| c.state().is_available() && destinations.contains_key(&c.destination()));
        let plan = self.ctx.plans.get(version.plan_id()).await?;
        let mut redeliver = Vec::new();
        for id in &bad {
            let connected = match destinations.get(id) {
                Some(d) => is_connected(&self.ctx, d).await,
                None => false,
            };
            if !has_source {
                // A copy that never got there cannot be there now.
                let had_file = version.copy(*id).is_some_and(|c| c.state().holds_file());
                if destinations.contains_key(id) && had_file && !looked_at.contains(id) {
                    out.unreachable.push(name(id));
                }
                continue;
            }
            // The synchronizer only delivers to the destinations a live task uses now.
            let used = destinations.get(id).is_some_and(Destination::is_enabled)
                && plan
                    .as_ref()
                    .is_some_and(|p| !p.is_deleted() && p.targets().contains(*id));
            if !used {
                out.not_targets.push(name(id));
                continue;
            }
            redeliver.push(*id);
            if connected {
                out.queued.push(name(id));
            } else {
                out.waiting.push(name(id));
            }
        }
        // One that could not be looked at may still have it: not lost yet.
        out.unrecoverable = !has_source
            && out.unreachable.is_empty()
            && (!bad.is_empty() || !version.status().is_available());
        if redeliver.is_empty() {
            return Ok(out);
        }
        (out.locked_sources, out.away_sources) =
            self.blocked_sources(&version, &destinations).await?;
        let now = self.ctx.clock.now();
        crate::catalog_update::update_version(&*self.ctx.versions, version.id(), |fresh| {
            for id in &redeliver {
                if let Err(e) = fresh.request_redelivery(*id, now) {
                    tracing::debug!(destination = %id, error = %e, "copy changed while repaired");
                }
            }
            Ok(Some(()))
        })
        .await?;
        for id in redeliver {
            self.ctx.sync.deliver_now(Some(id));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::catalog::CopyState;
    use arka_domain::tasks::{BackupPlan, PlanTarget, PlanTargets};
    use futures::executor::block_on;
    use pretty_assertions::assert_eq;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::bus::CommandBus;
    use crate::execution::RunOutcome;
    use crate::ops::testing::OpsFakes;
    use crate::ports::PlanRepository;
    use crate::storage::sync::{CopySynchronizer, NoProgress, SyncReport};
    use crate::storage::testing::{FakeCopyStore, StorageFakes};
    use crate::testing::{TestEnv, mysql_access};

    struct Setup {
        env: TestEnv,
        fakes: StorageFakes,
        ops: OpsFakes,
        bus: CommandBus,
        usb: DestinationId,
        store: Arc<FakeCopyStore>,
        plan: BackupPlan,
        version: VersionId,
    }

    /// One version, stored in *Este Mac* (primary) and in a remote-like destination.
    fn setup() -> Setup {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        env.secrets.insert("arka/web-01/mysql", "pw");
        let plan = env.seed_db_plan(&server, "shop");
        let fakes = StorageFakes::new(&env);
        let store = Arc::new(FakeCopyStore::new(env.store.clone(), "/srv/arka").remote());
        let (usb, store) = fakes.seed_with(
            "NAS",
            "AAAA-1111",
            arka_domain::storage::DestinationKind::NetworkShare,
            store,
        );
        let plan = targets(
            &env,
            &plan,
            vec![
                PlanTarget::primary(fakes.this_mac()),
                PlanTarget::copy(usb.id()),
            ],
        );
        let run = env.queue_run(&plan);
        let pipeline = env.pipeline().with_storage(fakes.ctx.clone());
        let RunOutcome::Succeeded { version, .. } =
            block_on(pipeline.execute(run, CancellationToken::new())).unwrap()
        else {
            panic!("the run failed");
        };
        let ops = OpsFakes::new();
        let builder =
            crate::commands::register_all(CommandBus::builder_without_transactions(), &env.ctx);
        let bus = crate::storage::register_catalog_overrides(
            builder,
            &env.ctx,
            &ops.context(&env),
            &fakes.ctx,
        )
        .build();
        Setup {
            usb: usb.id(),
            env,
            fakes,
            ops,
            bus,
            store,
            plan,
            version,
        }
    }

    fn targets(env: &TestEnv, plan: &BackupPlan, targets: Vec<PlanTarget>) -> BackupPlan {
        let mut stored = env.plan(plan.id());
        stored
            .change_targets(PlanTargets::new(targets).unwrap(), env.clock.now())
            .unwrap();
        block_on(env.plans.save(&mut stored)).unwrap();
        env.plan(plan.id())
    }

    impl Setup {
        fn file(&self) -> String {
            self.env.version(self.version).file().to_string()
        }

        fn mark(&self, change: impl Fn(&mut BackupVersion)) {
            block_on(crate::catalog_update::update_version(
                &*self.fakes.ctx.versions,
                self.version,
                |v| {
                    change(v);
                    Ok(Some(()))
                },
            ))
            .unwrap();
        }

        /// The file of *Este Mac* is gone.
        fn lose_this_mac(&self) {
            let file = self.env.version(self.version).file().clone();
            block_on(self.fakes.ctx.this_mac.delete(&file)).unwrap();
            self.ops.verifier.remove(file.as_str());
            let (mac, now) = (self.fakes.this_mac(), self.env.clock.now());
            self.mark(|v| v.mark_copy_missing(mac, now).unwrap());
        }

        fn repair(&self) -> VersionRepairDto {
            block_on(self.bus.dispatch(RepairVersion {
                version_id: self.version.to_string(),
            }))
            .unwrap()
        }

        fn state(&self, destination: DestinationId) -> CopyState {
            self.env
                .version(self.version)
                .copy(destination)
                .unwrap()
                .state()
                .clone()
        }

        fn sync(&self, destination: DestinationId) -> SyncReport {
            let sync = CopySynchronizer::new(self.fakes.ctx.clone(), Arc::new(NoProgress));
            block_on(sync.deliver(destination, &CancellationToken::new())).unwrap()
        }
    }

    #[test]
    fn a_missing_primary_is_written_again_from_the_other_copy() {
        let s = setup();
        let mac = s.fakes.this_mac();
        s.lose_this_mac();
        let out = s.repair();
        assert_eq!(out.queued, vec!["Este Mac".to_owned()]);
        assert!(!out.unrecoverable);
        assert_eq!(s.state(mac), CopyState::Pending);
        assert_eq!(*s.fakes.sync.pokes.lock().unwrap(), vec![Some(mac)]);
        assert_eq!(s.sync(mac).delivered, 1);
        assert_eq!(s.state(mac), CopyState::Available);
        assert!(s.env.store.has_file(&s.file()));
        assert_eq!(s.env.events_named("VersionVerified"), 1);
        assert!(s.env.store.staging_is_empty());
    }

    #[test]
    fn a_damaged_file_gives_way_to_the_sound_copy_only_once_it_is_read() {
        let s = setup();
        let sound = s.store.file(&s.file()).unwrap();
        s.store.put(&s.file(), b"rotten".to_vec(), "");
        let (usb, now) = (s.usb, s.env.clock.now());
        s.mark(|v| v.mark_copy_corrupt(usb, now).unwrap());
        assert_eq!(s.repair().queued, vec!["NAS".to_owned()]);
        // The source is damaged too: the bad file is not touched.
        let healthy = s.env.store.file(&s.file()).unwrap();
        s.env.store.put_file(&s.file(), b"rotten too");
        assert_eq!(s.sync(usb).delivered, 0);
        assert_eq!(s.store.file(&s.file()).unwrap(), b"rotten");
        // Sound again: it replaces it.
        s.env.store.put_file(&s.file(), &healthy);
        let mac = s.fakes.this_mac();
        s.mark(|v| v.mark_copy_verified(mac, now).unwrap());
        assert_eq!(s.sync(usb).delivered, 1);
        assert_eq!(s.store.file(&s.file()).unwrap(), sound);
        assert_eq!(s.state(usb), CopyState::Available);
    }

    #[test]
    fn a_file_that_is_back_is_recognised_by_its_content() {
        let s = setup();
        let (usb, now) = (s.usb, s.env.clock.now());
        s.mark(|v| v.mark_copy_missing(usb, now).unwrap());
        let out = s.repair();
        assert_eq!(out.recovered, vec!["NAS".to_owned()]);
        assert!(out.queued.is_empty() && !out.unrecoverable);
        assert_eq!(s.state(usb), CopyState::Available);
        assert!(s.fakes.sync.pokes.lock().unwrap().is_empty());
        assert!(s.env.store.staging_is_empty());
        // Another file under that name is not the version.
        s.store.put(&s.file(), b"something else".to_vec(), "");
        s.mark(|v| v.mark_copy_missing(usb, now).unwrap());
        assert_eq!(s.repair().queued, vec!["NAS".to_owned()]);
    }

    #[test]
    fn a_disconnected_destination_waits() {
        let s = setup();
        let (usb, now) = (s.usb, s.env.clock.now());
        s.mark(|v| v.mark_copy_missing(usb, now).unwrap());
        s.store.unplug();
        let out = s.repair();
        assert_eq!(out.waiting, vec!["NAS".to_owned()]);
        assert_eq!(s.state(usb), CopyState::Pending);
    }

    #[test]
    fn a_destination_that_answers_but_cannot_be_read_is_not_a_lost_copy() {
        let s = setup();
        s.lose_this_mac();
        let (usb, now) = (s.usb, s.env.clock.now());
        s.mark(|v| v.mark_copy_corrupt(usb, now).unwrap());
        s.store.refuse_reads(true);
        let out = s.repair();
        assert_eq!(out.unreachable, vec!["NAS".to_owned()]);
        assert!(!out.unrecoverable, "nothing says the file is bad now");
        // It can be read again, and it was sound: the primary is written from it.
        s.store.refuse_reads(false);
        let out = s.repair();
        assert_eq!(out.recovered, vec!["NAS".to_owned()]);
        assert_eq!(out.queued, vec!["Este Mac".to_owned()]);
    }

    #[test]
    fn a_source_that_is_away_is_named() {
        let s = setup();
        s.lose_this_mac();
        s.store.unplug();
        let out = s.repair();
        assert_eq!(out.away_sources, vec!["NAS".to_owned()]);
        assert!(!out.unrecoverable && out.locked_sources.is_empty());
        let mac = s.fakes.this_mac();
        assert_eq!(s.sync(mac).still_pending, 1);
        s.store.plug();
        assert_eq!(s.sync(mac).delivered, 1);
    }

    #[test]
    fn a_copy_that_was_never_delivered_does_not_keep_hope() {
        let s = setup();
        let (usb, now) = (s.usb, s.env.clock.now());
        s.mark(|v| {
            v.mark_copy_missing(usb, now).unwrap();
            v.request_redelivery(usb, now).unwrap();
            v.copy_failed(
                usb,
                arka_domain::tasks::TargetRole::Copy,
                "denied",
                "no".to_owned(),
                now,
            )
            .unwrap();
        });
        s.lose_this_mac();
        s.store.unplug();
        let out = s.repair();
        assert!(out.unrecoverable && out.unreachable.is_empty(), "{out:?}");
    }

    #[test]
    fn a_version_lost_everywhere_is_said_and_left_as_it_is() {
        let s = setup();
        s.lose_this_mac();
        let (usb, now) = (s.usb, s.env.clock.now());
        let file = s.env.version(s.version).file().clone();
        block_on(crate::ports::DestinationStore::delete(&*s.store, &file)).unwrap();
        s.mark(|v| v.mark_copy_missing(usb, now).unwrap());
        // Away, it might still have it.
        s.store.unplug();
        let out = s.repair();
        assert_eq!(out.unreachable, vec!["NAS".to_owned()]);
        assert!(!out.unrecoverable);
        s.store.plug();
        let out = s.repair();
        assert!(out.unrecoverable);
        assert_eq!(out.status, VersionStatusDto::Missing);
        assert_eq!(s.state(usb), CopyState::Missing);
        assert!(s.fakes.sync.pokes.lock().unwrap().is_empty());
    }

    #[test]
    fn a_destination_the_task_no_longer_uses_is_not_written() {
        let s = setup();
        let (usb, now) = (s.usb, s.env.clock.now());
        s.store.put(&s.file(), b"rotten".to_vec(), "");
        s.mark(|v| v.mark_copy_corrupt(usb, now).unwrap());
        targets(
            &s.env,
            &s.plan,
            vec![PlanTarget::primary(s.fakes.this_mac())],
        );
        let out = s.repair();
        assert_eq!(out.not_targets, vec!["NAS".to_owned()]);
        assert_eq!(s.state(usb), CopyState::Corrupt);
    }

    #[test]
    fn a_version_of_a_deleted_task_does_not_wait_forever() {
        let s = setup();
        let (usb, now) = (s.usb, s.env.clock.now());
        s.store.put(&s.file(), b"rotten".to_vec(), "");
        s.mark(|v| v.mark_copy_corrupt(usb, now).unwrap());
        let mut plan = s.env.plan(s.plan.id());
        plan.delete(now).unwrap();
        block_on(s.env.plans.save(&mut plan)).unwrap();
        assert_eq!(s.repair().not_targets, vec!["NAS".to_owned()]);
        assert_eq!(s.state(usb), CopyState::Corrupt);
    }
}
