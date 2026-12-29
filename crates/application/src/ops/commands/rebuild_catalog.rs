//! `RebuildCatalog` (RF-25, Ajustes → Diagnóstico → "Reconstruir el registro"): rebuilds the
//! registry of versions from the repository, reading the sidecar index of each version first
//! and its `manifest.json` + `.sha256` otherwise ([`crate::ops::rebuild`]). The changes are
//! applied in one transaction, after the scan.

use std::sync::Arc;

use arka_domain::catalog::{BackupVersion, NewVersion};
use arka_domain::shared::{RunId, VersionId};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler, ErasedOutput, TransactionScope};
use crate::context::AppContext;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::dto::RebuildResultDto;
use crate::ops::ports::{ActivityRecorder, RepositoryScanner, VersionCatalog};
use crate::ops::rebuild::plan_rebuild;
use crate::ports::{Clock, PlanRepository, VersionRepository};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RebuildCatalog;

impl Command for RebuildCatalog {
    type Output = RebuildResultDto;
    const NAME: &'static str = "RebuildCatalog";
    /// The scan reads the repository first; the changes then go in their own transaction.
    const TRANSACTIONAL: bool = false;
}

pub struct RebuildCatalogHandler {
    scanner: Arc<dyn RepositoryScanner>,
    catalog: Arc<dyn VersionCatalog>,
    plans: Arc<dyn PlanRepository>,
    versions: Arc<dyn VersionRepository>,
    activity: Arc<dyn ActivityRecorder>,
    scope: Arc<dyn TransactionScope>,
    clock: Arc<dyn Clock>,
}

impl RebuildCatalogHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            scanner: ops.scanner.clone(),
            catalog: ops.catalog.clone(),
            plans: ctx.plans.clone(),
            versions: ctx.versions.clone(),
            activity: ops.activity.clone(),
            scope: ops.scope.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[async_trait]
impl CommandHandler<RebuildCatalog> for RebuildCatalogHandler {
    async fn handle(&self, _: RebuildCatalog) -> Result<RebuildResultDto, AppError> {
        let plan = plan_rebuild(&*self.scanner, &*self.catalog, &*self.plans).await?;
        let now = self.clock.now();
        let result = RebuildResultDto {
            added: count(plan.add.len()),
            marked_missing: count(plan.mark_missing.len()),
            recovered: count(plan.recover.len()),
        };
        let versions = self.versions.clone();
        let activity = self.activity.clone();
        let summary = result.clone();
        self.scope
            .run(Box::pin(async move {
                for addition in plan.add {
                    let s = addition.scanned;
                    // Keep the id of the index when nobody uses it (same version, same id).
                    let id = match s.version_id {
                        Some(id) if versions.get(id).await?.is_none() => id,
                        _ => VersionId::new(),
                    };
                    let found_in = s.destination;
                    let sealed = s.sealed.clone();
                    // An encrypted copy: the version is the clear zip, the copy its `.age`.
                    let stored = sealed.as_ref().map_or_else(
                        || (s.stored_size, s.sha256.clone()),
                        |sealed| (sealed.size, sealed.sha256.clone()),
                    );
                    let found_in = match (found_in, &sealed) {
                        (None, Some(_)) => Some(arka_domain::storage::THIS_MAC_DESTINATION),
                        (other, _) => other,
                    };
                    let new = NewVersion {
                        id,
                        plan: addition.plan,
                        server: addition.server,
                        run: s.run_id.unwrap_or_else(RunId::new),
                        kind: s.kind,
                        created_at: s.created_at.unwrap_or(now),
                        file: s.file,
                        original_size: s.original_size,
                        stored_size: s.stored_size,
                        sha256: s.sha256,
                        contents: s.contents,
                        warnings: s.warnings,
                        // A tree (ADR-013): the sizes of the version come from its statistics.
                        dedup: s.dedup,
                    };
                    let mut version = match found_in {
                        Some(destination) => {
                            let mut v =
                                BackupVersion::record_delivered(new, destination, stored, now);
                            if let Some(sealed) = sealed {
                                v.seal_copy(destination, Some(sealed.key))?;
                            }
                            v
                        }
                        None => BackupVersion::record(new, now),
                    };
                    versions.save(&mut version).await?;
                }
                for mut version in plan.mark_missing {
                    version.mark_missing(now)?;
                    versions.save(&mut version).await?;
                }
                for (mut version, found) in plan.recover {
                    // Only the copy that was actually found: `mark_verified` would prefer the
                    // primary one even when it is the one that is missing or corrupt.
                    let destination = found
                        .destination
                        .unwrap_or(arka_domain::storage::THIS_MAC_DESTINATION);
                    let key = found.sealed.as_ref().map(|s| s.key.clone());
                    if version
                        .copy(destination)
                        .is_some_and(|c| c.state().holds_file() && c.key() == key.as_ref())
                    {
                        version.mark_copy_verified(destination, now)?;
                    } else {
                        // Not where the registry had it (a disk copied by hand): a copy of its
                        // own, instead of an error that would undo the whole rebuild.
                        let stored = found.sealed.as_ref().map_or_else(
                            || (found.stored_size, found.sha256.clone()),
                            |s| (s.size, s.sha256.clone()),
                        );
                        version.copy_stored(
                            destination,
                            arka_domain::tasks::TargetRole::Copy,
                            stored,
                            now,
                        )?;
                        version.seal_copy(destination, key)?;
                    }
                    versions.save(&mut version).await?;
                }
                if summary.added + summary.marked_missing + summary.recovered > 0 {
                    activity
                        .record(
                            now,
                            ActivityCategory::System,
                            ActivityLevel::Info,
                            "catalog.rebuilt",
                            format!(
                                "Registro reconstruido desde el repositorio: {} versiones \
                                 añadidas, {} marcadas como desaparecidas y {} recuperadas",
                                summary.added, summary.marked_missing, summary.recovered
                            ),
                        )
                        .await?;
                }
                Ok(Box::new(()) as ErasedOutput)
            }))
            .await?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::catalog::VersionStatus;
    use arka_time::SignedDuration;
    use futures::executor::block_on;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::ops::queries::PreviewRebuildCatalog;
    use crate::ops::testing::{OpsFakes, scanned};
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn adds_marks_missing_recovers_and_is_idempotent() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        // In the registry and on disk.
        let kept = env.seed_version(&plan, env.clock.now(), 100);
        ops.scanner.push(scanned(
            kept.file().as_str(),
            Some(plan.id()),
            kept.sha256(),
        ));
        // In the registry, gone from disk.
        let gone = env.seed_version(&plan, env.clock.now() - SignedDuration::from_hours(24), 100);
        // On disk, unknown: named by its index, and found by its folder.
        let by_id = scanned(
            &format!("{}/2026-11-01_031500.zip", plan.repo_subdir().as_str()),
            Some(plan.id()),
            kept.sha256(),
        );
        let mut by_folder = scanned(
            &format!("{}/2026-11-02_031500.zip", plan.repo_subdir().as_str()),
            None,
            kept.sha256(),
        );
        by_folder.origin = crate::ops::ports::ScanOrigin::Manifest;
        ops.scanner.push(by_id.clone());
        ops.scanner.push(by_folder);
        // No task for it.
        ops.scanner.push(scanned(
            "other/db-x/2026-11-03_031500.zip",
            None,
            kept.sha256(),
        ));
        ops.scanner
            .unreadable("web-01/db-shop/broken.zip", "manifest.json missing");

        let preview = block_on(ops.queries(&env).ask(PreviewRebuildCatalog)).unwrap();
        assert_eq!(preview.scanned, 5);
        assert_eq!(preview.unchanged, 1);
        assert_eq!(preview.to_add.len(), 2);
        assert_eq!(
            preview.to_add[0].plan_name.as_deref(),
            Some(plan.name().as_str())
        );
        assert_eq!(preview.to_mark_missing.len(), 1);
        assert_eq!(preview.to_mark_missing[0].file, gone.file().as_str());
        assert_eq!(preview.unassigned.len(), 1);
        assert_eq!(preview.unreadable.len(), 1);
        assert!(env.versions.all().len() == 2, "the preview changes nothing");

        let bus = ops.commands(&env);
        let done = block_on(bus.dispatch(RebuildCatalog)).unwrap();
        assert_eq!(
            done,
            RebuildResultDto {
                added: 2,
                marked_missing: 1,
                recovered: 0
            }
        );
        assert_eq!(env.version(gone.id()).status(), VersionStatus::Missing);
        let all = env.versions.all();
        assert_eq!(all.len(), 4);
        let added = all
            .iter()
            .find(|v| v.file().as_str() == by_id.file.as_str())
            .unwrap();
        assert_eq!(
            added.id(),
            by_id.version_id.unwrap(),
            "the id of the index is kept"
        );
        assert_eq!(added.plan_id(), plan.id());
        assert_eq!(ops.activity.keys(), vec!["catalog.rebuilt"]);

        // Idempotent.
        let again = block_on(bus.dispatch(RebuildCatalog)).unwrap();
        assert_eq!(
            again,
            RebuildResultDto {
                added: 0,
                marked_missing: 0,
                recovered: 0
            }
        );
        assert_eq!(env.versions.all().len(), 4);
        assert_eq!(ops.activity.keys().len(), 1, "nothing changed: no entry");

        // The missing file comes back with the same hash: recovered.
        ops.scanner.push(scanned(
            gone.file().as_str(),
            Some(plan.id()),
            gone.sha256(),
        ));
        let back = block_on(bus.dispatch(RebuildCatalog)).unwrap();
        assert_eq!(back.recovered, 1);
        assert_eq!(env.version(gone.id()).status(), VersionStatus::Available);
    }

    #[test]
    fn a_missing_version_found_on_another_disk_gets_a_copy_there() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 100);
        let mut version = env.version(v.id());
        version.mark_missing(env.clock.now()).unwrap();
        version.pull_events();
        block_on(env.versions.save(&mut version)).unwrap();
        // A disk the user copied by hand: the registry has no copy there.
        let usb = arka_domain::shared::DestinationId::new();
        let mut found = scanned(v.file().as_str(), Some(plan.id()), v.sha256());
        found.destination = Some(usb);
        ops.scanner.push(found);
        let done = block_on(ops.commands(&env).dispatch(RebuildCatalog)).unwrap();
        assert_eq!(done.recovered, 1);
        let after = env.version(v.id());
        assert_eq!(after.status(), VersionStatus::Available);
        assert!(after.copy(usb).unwrap().state().is_available());
    }

    #[test]
    fn a_destination_that_could_not_be_scanned_is_not_missing() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let usb = arka_domain::shared::DestinationId::new();
        let v = env.seed_version(&plan, env.clock.now(), 100);
        let mut version = env.version(v.id());
        version
            .copy_stored(
                usb,
                arka_domain::tasks::TargetRole::Copy,
                (arka_domain::shared::ByteSize::new(10), v.sha256().clone()),
                env.clock.now(),
            )
            .unwrap();
        version.pull_events();
        block_on(env.versions.save(&mut version)).unwrap();
        // The scan saw neither copy (the USB is unplugged, so it could not look) but it says
        // which destination it could not look at.
        ops.scanner.unscanned(usb);

        let preview = block_on(ops.queries(&env).ask(PreviewRebuildCatalog)).unwrap();
        assert!(
            preview.to_mark_missing.is_empty(),
            "{:?}",
            preview.to_mark_missing
        );
        let done = block_on(ops.commands(&env).dispatch(RebuildCatalog)).unwrap();
        assert_eq!(done.marked_missing, 0);
        assert_eq!(env.version(v.id()).status(), VersionStatus::Available);
    }

    #[test]
    fn a_version_whose_index_names_a_deleted_plan_is_unassigned() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let mut deleted = env.plan(plan.id());
        deleted.delete(env.clock.now()).unwrap();
        block_on(env.plans.save(&mut deleted)).unwrap();
        ops.scanner.push(scanned(
            &format!("{}/2026-11-01_031500.zip", plan.repo_subdir().as_str()),
            Some(plan.id()),
            &crate::testing::fake_sha256(b"z"),
        ));
        let preview = block_on(ops.queries(&env).ask(PreviewRebuildCatalog)).unwrap();
        assert_eq!(preview.to_add.len(), 0, "a deleted task is not a home");
        assert_eq!(preview.unassigned.len(), 1);
        let done = block_on(ops.commands(&env).dispatch(RebuildCatalog)).unwrap();
        assert_eq!(done.added, 0);
        assert!(env.versions.all().is_empty());
    }

    #[test]
    fn a_recovered_copy_is_the_one_found_not_the_primary() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 100);
        let usb = arka_domain::shared::DestinationId::new();
        let mac = arka_domain::storage::THIS_MAC_DESTINATION;
        let mut version = env.version(v.id());
        version
            .copy_stored(
                usb,
                arka_domain::tasks::TargetRole::Copy,
                (arka_domain::shared::ByteSize::new(10), v.sha256().clone()),
                env.clock.now(),
            )
            .unwrap();
        version.mark_copy_missing(mac, env.clock.now()).unwrap();
        version.mark_copy_missing(usb, env.clock.now()).unwrap();
        version.pull_events();
        block_on(env.versions.save(&mut version)).unwrap();
        assert_eq!(env.version(v.id()).status(), VersionStatus::Missing);

        // The file is back, but only on the pen drive.
        let mut found = scanned(v.file().as_str(), Some(plan.id()), v.sha256());
        found.destination = Some(usb);
        ops.scanner.push(found);
        let done = block_on(ops.commands(&env).dispatch(RebuildCatalog)).unwrap();
        assert_eq!(done.recovered, 1);
        let after = env.version(v.id());
        assert!(after.copy(usb).unwrap().state().is_available());
        assert!(
            matches!(
                after.copy(mac).unwrap().state(),
                arka_domain::catalog::CopyState::Missing
            ),
            "the primary copy is not the one that was found"
        );
    }

    #[test]
    fn a_version_found_only_in_another_destination_keeps_its_copy_there() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let usb = arka_domain::shared::DestinationId::new();
        let mut found = scanned(
            &format!("{}/2026-11-03_031500.zip", plan.repo_subdir().as_str()),
            Some(plan.id()),
            &crate::testing::fake_sha256(b"x"),
        );
        found.destination = Some(usb);
        ops.scanner.push(found);
        block_on(ops.commands(&env).dispatch(RebuildCatalog {})).unwrap();
        let v = env.versions.all().pop().unwrap();
        assert_eq!(v.copies().len(), 1);
        assert_eq!(v.copies()[0].destination(), usb);
        assert!(v.copies()[0].state().is_available());
    }

    /// Issue #27: an encrypted copy of a locked destination reaches the preview marked
    /// `locked` (the UI says to unlock it and rebuild again) and is never added.
    #[test]
    fn a_locked_encrypted_copy_is_unreadable_and_marked_locked() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let sealed = format!("{}/2026-11-04_031500.zip.age", plan.repo_subdir().as_str());
        ops.scanner
            .locked(&sealed, "copia cifrada: desbloquea el destino");
        ops.scanner
            .unreadable("web-01/db-shop/broken.zip", "manifest.json missing");
        let preview = block_on(ops.queries(&env).ask(PreviewRebuildCatalog)).unwrap();
        assert!(preview.to_add.is_empty());
        let locked: Vec<_> = preview.unreadable.iter().filter(|u| u.locked).collect();
        assert_eq!(locked.len(), 1);
        assert_eq!(locked[0].file, sealed);
        assert!(preview.unreadable.iter().any(|u| !u.locked));
        let done = block_on(ops.commands(&env).dispatch(RebuildCatalog {})).unwrap();
        assert_eq!(done.added, 0);
        assert!(env.versions.all().is_empty());
    }
}
