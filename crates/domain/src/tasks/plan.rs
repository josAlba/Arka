//! `BackupPlan` aggregate (SDD §6.3).

use chrono::{DateTime, Utc};

use super::{
    BackupOptions, MisfirePolicy, PlanName, PlanTargets, RepoSubdir, RetentionPolicy, Schedule,
    Source, SourceKind,
};
use crate::inventory::Server;
use crate::shared::{DomainError, DomainEvent, PlanId, ServerId, VersionFormat};
use crate::storage::Destination;

/// A backup task: one source of one server, plus schedule, retention and options.
/// It is drawn as **one line** of the schematic.
///
/// Invariants: the source access exists on the server and fits the source kind (checked
/// against the [`Server`] passed in, since aggregates only know each other by id); the
/// repository folder is derived once and never changes; a deleted plan cannot change.
/// Name uniqueness per server is checked by the application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPlan {
    id: PlanId,
    name: PlanName,
    server: ServerId,
    source: Source,
    schedule: Schedule,
    misfire: MisfirePolicy,
    retention: RetentionPolicy,
    /// Exactly one primary and 0..n copies (SDD §6.3, §6.11).
    targets: PlanTargets,
    options: BackupOptions,
    repo_subdir: RepoSubdir,
    enabled: bool,
    deleted: bool,
    version: u64,
    events: Vec<DomainEvent>,
}

/// Input of [`BackupPlan::create`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPlan {
    pub id: PlanId,
    pub name: PlanName,
    pub source: Source,
    pub schedule: Schedule,
    pub misfire: MisfirePolicy,
    pub retention: RetentionPolicy,
    pub options: BackupOptions,
}

/// Raw state of a [`BackupPlan`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanParts {
    pub id: PlanId,
    pub name: PlanName,
    pub server: ServerId,
    pub source: Source,
    pub schedule: Schedule,
    pub misfire: MisfirePolicy,
    pub retention: RetentionPolicy,
    pub targets: PlanTargets,
    pub options: BackupOptions,
    pub repo_subdir: RepoSubdir,
    pub enabled: bool,
    pub deleted: bool,
    pub version: u64,
}

/// Checks that `source` can run on `server`: its access kind fits the source kind and the
/// server has that access.
pub fn check_source_on_server(source: &Source, server: &Server) -> Result<(), DomainError> {
    source.check_access_compatibility()?;
    let access = source.access();
    if !server.has_access(access) {
        return Err(DomainError::AccessNotFound(access.as_str()));
    }
    Ok(())
}

/// `WhenConnected` needs a source on a removable volume (SDD §6.3.1).
fn check_schedule(schedule: &Schedule, source: &Source) -> Result<(), DomainError> {
    if schedule.is_when_connected() && source.volume().is_none() {
        return Err(DomainError::WhenConnectedNeedsVolume);
    }
    Ok(())
}

/// The backup mode fits the source (SDD §6.3.3): `Dedup` only for file sources (database
/// dumps stay zip, ADR-013).
pub fn check_format(options: &BackupOptions, source: &Source) -> Result<(), DomainError> {
    if options.format() == VersionFormat::Dedup && source.kind() != SourceKind::Files {
        return Err(DomainError::FormatNotSupportedBySource {
            source_kind: source.kind().as_str(),
            format: options.format().as_str(),
        });
    }
    Ok(())
}

/// Checks the destinations of a plan against what exists (SDD §6.3, §6.3.1): every target
/// is a live destination in `destinations`, and the source volume is not the volume of one
/// of them (it would copy the destination into itself).
pub fn check_targets(
    targets: &PlanTargets,
    source: &Source,
    destinations: &[Destination],
) -> Result<(), DomainError> {
    for target in targets.iter() {
        let Some(destination) = destinations
            .iter()
            .find(|d| d.id() == target.destination() && !d.is_removed())
        else {
            return Err(DomainError::InvalidTargets("a destination does not exist"));
        };
        if let (Some(volume), Some(dest)) = (source.volume(), destination.location().volume())
            && volume.uuid() == dest
        {
            return Err(DomainError::SourceVolumeIsDestination);
        }
    }
    Ok(())
}

impl BackupPlan {
    /// Creates an enabled plan on `server`. The repository folder is derived from the server
    /// name and the source, adding `-2`, `-3`… if it is in `taken_subdirs`.
    /// Emits `PlanCreated`.
    pub fn create(
        new: NewPlan,
        server: &Server,
        taken_subdirs: &[RepoSubdir],
        now: DateTime<Utc>,
    ) -> Result<Self, DomainError> {
        check_source_on_server(&new.source, server)?;
        check_schedule(&new.schedule, &new.source)?;
        check_format(&new.options, &new.source)?;
        super::check_hooks_on_server(new.options.hooks(), server)?;
        let repo_subdir =
            RepoSubdir::derive_unique(server.name().as_str(), &new.source, taken_subdirs.iter())?;
        let NewPlan {
            id,
            name,
            source,
            schedule,
            misfire,
            retention,
            options,
        } = new;
        let mut plan = Self {
            id,
            name,
            server: server.id(),
            source,
            schedule,
            misfire,
            retention,
            targets: PlanTargets::this_mac(),
            options,
            repo_subdir,
            enabled: true,
            deleted: false,
            version: 0,
            events: Vec::new(),
        };
        plan.events.push(DomainEvent::PlanCreated {
            plan_id: id,
            server_id: plan.server,
            name: plan.name.clone(),
            kind: plan.source.kind(),
            occurred_at: now,
        });
        if !plan.options.hooks().is_empty() {
            plan.push_hooks_changed(now);
        }
        Ok(plan)
    }

    /// Creates an imported plan (SDD §9.5): like [`Self::create`], but it keeps the
    /// repository folder of the exported plan (`folder`) when no other plan uses it, so a
    /// recovered Arka finds the versions of the plan where they are. A folder that is taken
    /// or absent is derived as usual. The plan starts **paused**: nothing copies before the
    /// user reviews the accesses. Emits `PlanCreated` and `PlanDisabled`.
    pub fn import(
        new: NewPlan,
        server: &Server,
        folder: Option<RepoSubdir>,
        taken_subdirs: &[RepoSubdir],
        now: DateTime<Utc>,
    ) -> Result<Self, DomainError> {
        let mut plan = Self::create(new, server, taken_subdirs, now)?;
        if let Some(folder) = folder.filter(|f| !taken_subdirs.contains(f)) {
            plan.repo_subdir = folder;
        }
        plan.disable(now)?;
        Ok(plan)
    }

    /// Rehydrates a plan from storage. **Only for repositories**: emits no events and does
    /// not re-validate invariants.
    #[must_use]
    pub fn restore(parts: PlanParts) -> Self {
        let PlanParts {
            id,
            name,
            server,
            source,
            schedule,
            misfire,
            retention,
            targets,
            options,
            repo_subdir,
            enabled,
            deleted,
            version,
        } = parts;
        Self {
            id,
            name,
            server,
            source,
            schedule,
            misfire,
            retention,
            targets,
            options,
            repo_subdir,
            enabled,
            deleted,
            version,
            events: Vec::new(),
        }
    }

    /// Renames the plan (the repository folder does not change). Emits `PlanUpdated`.
    pub fn rename(&mut self, name: PlanName, now: DateTime<Utc>) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.name != name {
            self.name = name;
            self.push_updated(now);
        }
        Ok(())
    }

    /// Changes the source details (tables, globs, flags). The resource itself (kind, access,
    /// database or root) cannot change: create a new plan for that. Emits `PlanUpdated`.
    pub fn update_source(
        &mut self,
        source: Source,
        server: &Server,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if server.id() != self.server {
            return Err(DomainError::ServerMismatch);
        }
        check_source_on_server(&source, server)?;
        if source.resource_identity() != self.source.resource_identity() {
            return Err(DomainError::ResourceIdentityChanged);
        }
        check_schedule(&self.schedule, &source)?;
        if self.source != source {
            self.source = source;
            self.push_updated(now);
        }
        Ok(())
    }

    /// Changes when the plan runs. Emits `PlanUpdated`.
    pub fn reschedule(
        &mut self,
        schedule: Schedule,
        misfire: MisfirePolicy,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        check_schedule(&schedule, &self.source)?;
        if self.schedule != schedule || self.misfire != misfire {
            self.schedule = schedule;
            self.misfire = misfire;
            self.push_updated(now);
        }
        Ok(())
    }

    /// Changes compression, timeouts, retries, scripts and the backup mode. Emits
    /// `PlanUpdated`, plus `PlanHooksChanged` and `PlanFormatChanged` when those change (the
    /// versions already made keep their format).
    pub fn change_options(
        &mut self,
        options: BackupOptions,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        check_format(&options, &self.source)?;
        if self.options != options {
            let hooks_changed = self.options.hooks() != options.hooks();
            let previous_format = self.options.format();
            self.options = options;
            self.push_updated(now);
            if hooks_changed {
                self.push_hooks_changed(now);
            }
            if previous_format != self.options.format() {
                self.push_format_changed(previous_format, now);
            }
        }
        Ok(())
    }

    /// `PlanFormatChanged` from `from` to the current mode (SDD §6.3.3, audit).
    fn push_format_changed(&mut self, from: VersionFormat, now: DateTime<Utc>) {
        self.events.push(DomainEvent::PlanFormatChanged {
            plan_id: self.id,
            server_id: self.server,
            from,
            to: self.options.format(),
            occurred_at: now,
        });
    }

    /// `PlanHooksChanged` with the current scripts (SDD §10.12, audit).
    fn push_hooks_changed(&mut self, now: DateTime<Utc>) {
        let hooks = self.options.hooks();
        let event = DomainEvent::PlanHooksChanged {
            plan_id: self.id,
            server_id: self.server,
            before: hooks.before.as_ref().map(super::HookCommand::display),
            after: hooks.after.as_ref().map(super::HookCommand::display),
            occurred_at: now,
        };
        self.events.push(event);
    }

    /// Changes the retention policy. Emits `RetentionChanged` with the previous and new
    /// values.
    pub fn change_retention(
        &mut self,
        retention: RetentionPolicy,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.retention != retention {
            let previous = self.retention;
            self.retention = retention;
            self.events.push(DomainEvent::RetentionChanged {
                plan_id: self.id,
                server_id: self.server,
                previous,
                current: retention,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Changes the destinations (primary, copies and their retention). The caller checks
    /// them against the existing destinations ([`check_targets`]). Emits `TargetsChanged`.
    pub fn change_targets(
        &mut self,
        targets: PlanTargets,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.targets != targets {
            self.targets = targets;
            self.events.push(DomainEvent::TargetsChanged {
                plan_id: self.id,
                server_id: self.server,
                primary: self.targets.primary().destination(),
                copies: self.targets.copies().map(|t| t.destination()).collect(),
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Emits `PlanEnabled` if it was disabled.
    pub fn enable(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if !self.enabled {
            self.enabled = true;
            self.events.push(DomainEvent::PlanEnabled {
                plan_id: self.id,
                server_id: self.server,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Emits `PlanDisabled` if it was enabled.
    pub fn disable(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.enabled {
            self.enabled = false;
            self.events.push(DomainEvent::PlanDisabled {
                plan_id: self.id,
                server_id: self.server,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Deletes the plan (its versions stay in the catalog). Emits `PlanDeleted`.
    pub fn delete(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
        self.ensure_alive()?;
        self.deleted = true;
        self.enabled = false;
        self.events.push(DomainEvent::PlanDeleted {
            plan_id: self.id,
            server_id: self.server,
            occurred_at: now,
        });
        Ok(())
    }

    /// Takes the pending domain events.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    fn ensure_alive(&self) -> Result<(), DomainError> {
        if self.deleted {
            Err(DomainError::PlanDeleted)
        } else {
            Ok(())
        }
    }

    fn push_updated(&mut self, now: DateTime<Utc>) {
        self.events.push(DomainEvent::PlanUpdated {
            plan_id: self.id,
            server_id: self.server,
            occurred_at: now,
        });
    }

    // --- Getters -------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> PlanId {
        self.id
    }

    #[must_use]
    pub const fn name(&self) -> &PlanName {
        &self.name
    }

    #[must_use]
    pub const fn server_id(&self) -> ServerId {
        self.server
    }

    #[must_use]
    pub const fn source(&self) -> &Source {
        &self.source
    }

    #[must_use]
    pub const fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    #[must_use]
    pub const fn misfire_policy(&self) -> MisfirePolicy {
        self.misfire
    }

    #[must_use]
    pub const fn retention(&self) -> &RetentionPolicy {
        &self.retention
    }

    #[must_use]
    pub const fn targets(&self) -> &PlanTargets {
        &self.targets
    }

    #[must_use]
    pub const fn options(&self) -> &BackupOptions {
        &self.options
    }

    #[must_use]
    pub const fn repo_subdir(&self) -> &RepoSubdir {
        &self.repo_subdir
    }

    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[must_use]
    pub const fn is_deleted(&self) -> bool {
        self.deleted
    }

    /// Enabled and with a timed schedule (cron or interval): the scheduler must track it.
    /// `WhenConnected` plans are fired by the mount of their volume.
    #[must_use]
    pub const fn is_scheduled(&self) -> bool {
        self.enabled && !self.deleted && self.schedule.is_timed()
    }

    /// Optimistic-concurrency version, managed by the repository.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::inventory::{
        Access, AccessKind, Host, Port, SecretRef, ServerName, SshAuth, TlsMode, Username,
    };
    use crate::tasks::{
        CronExpr, DbName, Glob, RemotePath, TableFilter, TableName, TableSelection,
    };

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 26, 3, 15, 0).unwrap()
    }

    fn server() -> Server {
        let mut s = Server::register(
            ServerId::new(),
            ServerName::new("web-01").unwrap(),
            Host::parse("10.0.0.12").unwrap(),
            vec![
                Access::MySql {
                    port: Port::MYSQL,
                    user: Username::new("backup").unwrap(),
                    secret: SecretRef::new("k/mysql").unwrap(),
                    tls: TlsMode::Preferred,
                    tunnel: None,
                    certificate: None,
                },
                Access::Sftp {
                    port: Port::SSH,
                    user: Username::new("deploy").unwrap(),
                    auth: SshAuth::Password(SecretRef::new("k/sftp").unwrap()),
                    host_key: None,
                    jump: None,
                },
            ],
            vec![],
            now(),
        )
        .unwrap();
        s.pull_events();
        s
    }

    fn db_source(name: &str) -> Source {
        Source::Database {
            access: AccessKind::MySql,
            database: DbName::new(name).unwrap(),
            selection: TableSelection::all(),
            container: None,
            file: None,
        }
    }

    fn new_plan(source: Source) -> NewPlan {
        NewPlan {
            id: PlanId::new(),
            name: PlanName::new("shop (MySQL)").unwrap(),
            source,
            schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
            misfire: MisfirePolicy::RunOnce,
            retention: RetentionPolicy::basic(),
            options: BackupOptions::default(),
        }
    }

    fn plan() -> (BackupPlan, Server) {
        let server = server();
        let mut plan =
            BackupPlan::create(new_plan(db_source("shop")), &server, &[], now()).unwrap();
        plan.pull_events();
        (plan, server)
    }

    #[test]
    fn imported_plans_keep_their_folder_and_start_paused() {
        let server = server();
        let folder = RepoSubdir::parse("old-name/db-shop").unwrap();
        let mut plan = BackupPlan::import(
            new_plan(db_source("shop")),
            &server,
            Some(folder.clone()),
            &[],
            now(),
        )
        .unwrap();
        assert_eq!(plan.repo_subdir(), &folder);
        assert!(!plan.is_enabled());
        let names: Vec<_> = plan.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(names, vec!["PlanCreated", "PlanDisabled"]);
        // A folder another plan uses is derived again.
        let other = BackupPlan::import(
            new_plan(db_source("shop")),
            &server,
            Some(folder.clone()),
            std::slice::from_ref(&folder),
            now(),
        )
        .unwrap();
        assert_eq!(other.repo_subdir().as_str(), "web-01/db-shop");
        let derived =
            BackupPlan::import(new_plan(db_source("crm")), &server, None, &[], now()).unwrap();
        assert_eq!(derived.repo_subdir().as_str(), "web-01/db-crm");
    }

    #[test]
    fn create_derives_subdir_and_emits_event() {
        let server = server();
        let mut plan =
            BackupPlan::create(new_plan(db_source("shop")), &server, &[], now()).unwrap();
        assert_eq!(plan.repo_subdir().as_str(), "web-01/db-shop");
        assert_eq!(plan.server_id(), server.id());
        assert!(plan.is_enabled());
        assert!(plan.is_scheduled());
        let events = plan.pull_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name(), "PlanCreated");
    }

    #[test]
    fn create_avoids_taken_subdirs() {
        let server = server();
        let taken = [RepoSubdir::parse("web-01/db-shop").unwrap()];
        let plan = BackupPlan::create(new_plan(db_source("shop")), &server, &taken, now()).unwrap();
        assert_eq!(plan.repo_subdir().as_str(), "web-01/db-shop-2");
    }

    #[test]
    fn source_access_must_exist_and_fit() {
        let server = server();
        let postgres = Source::Database {
            access: AccessKind::Postgres,
            database: DbName::new("crm").unwrap(),
            selection: TableSelection::all(),
            container: None,
            file: None,
        };
        assert_eq!(
            BackupPlan::create(new_plan(postgres), &server, &[], now()).unwrap_err(),
            DomainError::AccessNotFound("postgres")
        );
        let wrong = Source::Database {
            access: AccessKind::Sftp,
            database: DbName::new("crm").unwrap(),
            selection: TableSelection::all(),
            container: None,
            file: None,
        };
        assert!(matches!(
            BackupPlan::create(new_plan(wrong), &server, &[], now()),
            Err(DomainError::IncompatibleAccess { .. })
        ));
        let files = Source::Files {
            access: AccessKind::Sftp,
            root: RemotePath::new("/var/www").unwrap(),
            include: vec![Glob::new("**/*.php").unwrap()],
            exclude: vec![Glob::new("**/cache/**").unwrap()],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: crate::tasks::FileSelectionOptions::default(),
            docker_volume: None,
        };
        let plan = BackupPlan::create(new_plan(files), &server, &[], now()).unwrap();
        assert_eq!(plan.repo_subdir().as_str(), "web-01/files-var-www");
    }

    #[test]
    fn rename_keeps_subdir() {
        let (mut plan, _) = plan();
        plan.rename(PlanName::new("Tienda").unwrap(), now())
            .unwrap();
        assert_eq!(plan.name().as_str(), "Tienda");
        assert_eq!(plan.repo_subdir().as_str(), "web-01/db-shop");
        assert_eq!(plan.pull_events()[0].name(), "PlanUpdated");
        plan.rename(PlanName::new("Tienda").unwrap(), now())
            .unwrap();
        assert!(plan.pull_events().is_empty());
    }

    #[test]
    fn update_source_keeps_resource_identity() {
        let (mut plan, server) = plan();
        let selection =
            TableSelection::new(TableFilter::All, vec![TableName::new("logs").unwrap()]).unwrap();
        let narrowed = Source::Database {
            access: AccessKind::MySql,
            database: DbName::new("shop").unwrap(),
            selection,
            container: None,
            file: None,
        };
        plan.update_source(narrowed, &server, now()).unwrap();
        assert_eq!(plan.pull_events().len(), 1);
        assert_eq!(
            plan.update_source(db_source("crm"), &server, now())
                .unwrap_err(),
            DomainError::ResourceIdentityChanged
        );
        let other = self::server();
        assert_eq!(
            plan.update_source(db_source("shop"), &other, now())
                .unwrap_err(),
            DomainError::ServerMismatch
        );
    }

    #[test]
    fn enable_disable_and_retention_events() {
        let (mut plan, _) = plan();
        plan.disable(now()).unwrap();
        plan.disable(now()).unwrap();
        assert!(!plan.is_scheduled());
        plan.enable(now()).unwrap();
        plan.change_retention(RetentionPolicy::recommended(), now())
            .unwrap();
        plan.change_retention(RetentionPolicy::recommended(), now())
            .unwrap();
        let names: Vec<_> = plan.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            vec!["PlanDisabled", "PlanEnabled", "RetentionChanged"]
        );
    }

    #[test]
    fn reschedule_and_options() {
        let (mut plan, _) = plan();
        plan.reschedule(Schedule::Manual, MisfirePolicy::Skip, now())
            .unwrap();
        assert!(!plan.is_scheduled());
        assert_eq!(plan.misfire_policy(), MisfirePolicy::Skip);
        plan.change_options(BackupOptions::default(), now())
            .unwrap();
        assert_eq!(plan.pull_events().len(), 1);
    }

    #[test]
    fn deleted_plan_is_frozen() {
        let (mut plan, _) = plan();
        plan.delete(now()).unwrap();
        assert!(plan.is_deleted());
        assert_eq!(plan.enable(now()).unwrap_err(), DomainError::PlanDeleted);
        assert_eq!(plan.delete(now()).unwrap_err(), DomainError::PlanDeleted);
        assert_eq!(
            plan.rename(PlanName::new("x").unwrap(), now()).unwrap_err(),
            DomainError::PlanDeleted
        );
        assert_eq!(plan.pull_events().len(), 1);
    }

    #[test]
    fn restore_emits_nothing() {
        let (plan, _) = plan();
        let mut restored = BackupPlan::restore(PlanParts {
            id: plan.id(),
            name: plan.name().clone(),
            server: plan.server_id(),
            source: plan.source().clone(),
            schedule: plan.schedule().clone(),
            misfire: plan.misfire_policy(),
            retention: *plan.retention(),
            options: plan.options().clone(),
            repo_subdir: plan.repo_subdir().clone(),
            enabled: false,
            deleted: false,
            version: 4,
            targets: Default::default(),
        });
        assert!(restored.pull_events().is_empty());
        assert_eq!(restored.version(), 4);
    }

    fn files_source() -> Source {
        Source::Files {
            access: AccessKind::Sftp,
            root: RemotePath::new("/var/www").unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: crate::tasks::FileSelectionOptions::default(),
            docker_volume: None,
        }
    }

    fn dedup_options() -> BackupOptions {
        BackupOptions::default()
            .with_format(
                VersionFormat::Dedup,
                Some(crate::tasks::FullReadInterval::DEFAULT),
            )
            .unwrap()
    }

    #[test]
    fn dedup_is_only_for_file_sources() {
        let server = server();
        let mut new = new_plan(db_source("shop"));
        new.options = dedup_options();
        assert_eq!(
            BackupPlan::create(new, &server, &[], now()).unwrap_err(),
            DomainError::FormatNotSupportedBySource {
                source_kind: "database",
                format: "dedup"
            }
        );
        let (mut plan, _) = plan();
        assert!(plan.change_options(dedup_options(), now()).is_err());
        assert_eq!(plan.options().format(), VersionFormat::Zip);
        assert!(plan.pull_events().is_empty());

        let mut new = new_plan(files_source());
        new.options = dedup_options();
        let mut plan = BackupPlan::create(new, &server, &[], now()).unwrap();
        assert_eq!(plan.options().format(), VersionFormat::Dedup);
        let names: Vec<_> = plan.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(names, vec!["PlanCreated"]);
    }

    #[test]
    fn changing_the_mode_is_audited() {
        let server = server();
        let mut plan = BackupPlan::create(new_plan(files_source()), &server, &[], now()).unwrap();
        plan.pull_events();
        plan.change_options(dedup_options(), now()).unwrap();
        let events = plan.pull_events();
        assert!(events.iter().any(|e| matches!(
            e,
            DomainEvent::PlanFormatChanged {
                from: VersionFormat::Zip,
                to: VersionFormat::Dedup,
                ..
            }
        )));
        // Only the full read period changes: no format event.
        let longer = BackupOptions::default()
            .with_format(
                VersionFormat::Dedup,
                Some(crate::tasks::FullReadInterval::new(60).unwrap()),
            )
            .unwrap();
        plan.change_options(longer, now()).unwrap();
        let names: Vec<_> = plan.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(names, vec!["PlanUpdated"]);
        plan.change_options(BackupOptions::default(), now())
            .unwrap();
        assert!(plan.pull_events().iter().any(|e| matches!(
            e,
            DomainEvent::PlanFormatChanged {
                from: VersionFormat::Dedup,
                to: VersionFormat::Zip,
                ..
            }
        )));
    }
}
