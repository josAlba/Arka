//! What `RebuildCatalog` (RF-25) does, computed from a scan of the repository: shared by the
//! preview (`PreviewRebuildCatalog`) and the command.
//!
//! - A version file the registry does not know is **added** to the task it belongs to: the
//!   task named by its index (or manifest), or else the task whose repository folder holds
//!   it. Without such a task it is **unassigned** (import the configuration first).
//! - A registry entry whose file is gone is marked **missing**.
//! - A missing entry whose file is back, with the same SHA-256, is **recovered**.
//! - Deleted entries stay as history; known files are left alone. Running it twice changes
//!   nothing the second time.

use std::collections::{HashMap, HashSet};

use arka_domain::catalog::{BackupVersion, VersionStatus};
use arka_domain::shared::{DestinationId, PlanId, ServerId};
use arka_domain::tasks::BackupPlan;

use super::dto::{RebuildEntryDto, RebuildPreviewDto, RebuildSourceDto, UnreadableFileDto};
use super::ports::{RepositoryScanner, ScanOrigin, ScannedVersion, UnreadableFile, VersionCatalog};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::PlanRepository;

/// A scanned version and the task it goes to.
#[derive(Debug, Clone)]
pub(crate) struct Addition {
    pub scanned: ScannedVersion,
    pub plan: PlanId,
    pub server: ServerId,
    pub plan_name: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RebuildPlan {
    pub scanned: u32,
    pub unchanged: u32,
    pub add: Vec<Addition>,
    pub mark_missing: Vec<BackupVersion>,
    /// A missing entry whose file is back, with the destination it was found in.
    pub recover: Vec<(BackupVersion, Option<DestinationId>)>,
    pub unassigned: Vec<ScannedVersion>,
    pub unreadable: Vec<UnreadableFile>,
    /// Names of the live tasks (labels of the preview).
    pub plan_names: HashMap<PlanId, String>,
}

fn folder(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Scans the repository and compares it with the registry.
pub(crate) async fn plan_rebuild(
    scanner: &dyn RepositoryScanner,
    catalog: &dyn VersionCatalog,
    plans: &dyn PlanRepository,
) -> Result<RebuildPlan, AppError> {
    let scan = scanner.scan().await?;
    let known = catalog.all().await?;
    let by_file: HashMap<&str, &BackupVersion> =
        known.iter().map(|v| (v.file().as_str(), v)).collect();
    let known_ids: HashSet<_> = known.iter().map(BackupVersion::id).collect();
    let live = plans.list().await?;
    let by_folder: HashMap<&str, &BackupPlan> =
        live.iter().map(|p| (p.repo_subdir().as_str(), p)).collect();

    let mut out = RebuildPlan {
        scanned: u32::try_from(scan.versions.len() + scan.unreadable.len()).unwrap_or(u32::MAX),
        unreadable: scan.unreadable.clone(),
        plan_names: live
            .iter()
            .map(|p| (p.id(), p.name().as_str().to_owned()))
            .collect(),
        ..RebuildPlan::default()
    };
    let unscanned: HashSet<DestinationId> = scan.unscanned.iter().copied().collect();
    let mut present: HashSet<String> = scan.unreadable.iter().map(|u| u.file.clone()).collect();
    for scanned in scan.versions {
        present.insert(scanned.file.as_str().to_owned());
        if let Some(entry) = by_file.get(scanned.file.as_str()) {
            if entry.status() == VersionStatus::Missing && entry.sha256() == &scanned.sha256 {
                out.recover.push(((*entry).clone(), scanned.destination));
            } else {
                out.unchanged += 1;
            }
            continue;
        }
        if scanned.version_id.is_some_and(|id| known_ids.contains(&id)) {
            // The same version under another name: the registry already has it.
            out.unchanged += 1;
            continue;
        }
        let by_id = match scanned.plan_id {
            // A deleted task is history: its id must not take the version back (it would be
            // invisible and out of every retention and view). It falls back to its folder.
            Some(id) => plans.get(id).await?.filter(|p| !p.is_deleted()),
            None => None,
        };
        let plan = by_id.or_else(|| {
            by_folder
                .get(folder(scanned.file.as_str()))
                .map(|p| (*p).clone())
        });
        match plan {
            Some(plan) => out.add.push(Addition {
                plan: plan.id(),
                server: plan.server_id(),
                plan_name: plan.name().as_str().to_owned(),
                scanned,
            }),
            None => out.unassigned.push(scanned),
        }
    }
    for version in &known {
        let status = version.status();
        if status.is_deleted()
            || status == VersionStatus::Missing
            || present.contains(version.file().as_str())
        {
            continue;
        }
        // What a destination that could not be looked at holds is unknown: never degrade a
        // version by a disk that is unplugged or a server that is down. Without copies in the
        // registry either, nothing can be ruled out while something was not scanned.
        let known_elsewhere = !unscanned.is_empty()
            && (version.copies().is_empty()
                || version
                    .copies()
                    .iter()
                    .any(|c| unscanned.contains(&c.destination())));
        if known_elsewhere {
            out.unchanged += 1;
            continue;
        }
        out.mark_missing.push(version.clone());
    }
    Ok(out)
}

const fn source(origin: ScanOrigin) -> RebuildSourceDto {
    match origin {
        ScanOrigin::Index => RebuildSourceDto::Index,
        ScanOrigin::Manifest => RebuildSourceDto::Manifest,
        ScanOrigin::Catalog => RebuildSourceDto::Catalog,
    }
}

fn scanned_entry(v: &ScannedVersion, plan_name: Option<String>) -> RebuildEntryDto {
    RebuildEntryDto {
        file: v.file.as_str().to_owned(),
        plan_name: plan_name.or_else(|| v.plan_name.clone()),
        server_name: v.server_name.clone(),
        created_at: v.created_at.map(timestamp),
        stored_bytes: v.stored_size.bytes(),
        source: source(v.origin),
    }
}

fn catalog_entry(v: &BackupVersion, names: &HashMap<PlanId, String>) -> RebuildEntryDto {
    RebuildEntryDto {
        file: v.file().as_str().to_owned(),
        plan_name: names.get(&v.plan_id()).cloned(),
        server_name: None,
        created_at: Some(timestamp(v.created_at())),
        stored_bytes: v.stored_size().bytes(),
        source: RebuildSourceDto::Catalog,
    }
}

impl RebuildPlan {
    pub(crate) fn preview(&self) -> RebuildPreviewDto {
        RebuildPreviewDto {
            scanned: self.scanned,
            unchanged: self.unchanged,
            to_add: self
                .add
                .iter()
                .map(|a| scanned_entry(&a.scanned, Some(a.plan_name.clone())))
                .collect(),
            to_mark_missing: self
                .mark_missing
                .iter()
                .map(|v| catalog_entry(v, &self.plan_names))
                .collect(),
            to_recover: self
                .recover
                .iter()
                .map(|(v, _)| catalog_entry(v, &self.plan_names))
                .collect(),
            unassigned: self
                .unassigned
                .iter()
                .map(|v| scanned_entry(v, None))
                .collect(),
            unreadable: self
                .unreadable
                .iter()
                .map(|u| UnreadableFileDto {
                    file: u.file.clone(),
                    reason: u.reason.clone(),
                    locked: u.locked,
                })
                .collect(),
        }
    }
}
