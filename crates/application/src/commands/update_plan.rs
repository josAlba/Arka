//! `UpdatePlan`: name, source details, schedule and options (each optional).

use std::sync::Arc;

use arka_domain::shared::PlanId;
use arka_domain::tasks::PlanName;
use async_trait::async_trait;

use super::inputs::{MisfireInput, OptionsInput, ScheduleInput, SourceInput};
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, ServerRepository};
use crate::support::{ensure_plan_name_free, load_plan, load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UpdatePlan {
    pub plan_id: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub name: Option<String>,
    /// Tables, globs and flags; the resource itself (kind, access, database or root)
    /// cannot change.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub source: Option<SourceInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub schedule: Option<ScheduleInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub misfire: Option<MisfireInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub options: Option<OptionsInput>,
}

impl Command for UpdatePlan {
    type Output = ();
    const NAME: &'static str = "UpdatePlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id)?;
        if let Some(name) = &self.name {
            PlanName::new(name)?;
        }
        if let Some(source) = &self.source {
            source.parse()?;
        }
        if let Some(schedule) = &self.schedule {
            schedule.parse()?;
        }
        if let Some(options) = &self.options {
            options.parse()?;
        }
        Ok(())
    }
}

pub struct UpdatePlanHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    destinations: Arc<dyn crate::storage::ports::DestinationRepository>,
    clock: Arc<dyn Clock>,
}

impl UpdatePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            destinations: ctx.destinations.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<UpdatePlan> for UpdatePlanHandler {
    async fn handle(&self, cmd: UpdatePlan) -> Result<(), AppError> {
        let id: PlanId = parse_id(&cmd.plan_id)?;
        let mut plan = load_plan(&*self.plans, id).await?;
        let now = self.clock.now();
        if let Some(name) = &cmd.name {
            let name = PlanName::new(name)?;
            ensure_plan_name_free(&*self.plans, plan.server_id(), &name, Some(id)).await?;
            plan.rename(name, now)?;
        }
        if let Some(source) = &cmd.source {
            let server = load_server(&*self.servers, plan.server_id()).await?;
            let source = source.parse_on(server.id())?;
            // Changing only the volume of a files source changes `resource_identity` not,
            // so `update_source` alone would not see it: a volume that is the destination is
            // refused like in `ChangePlanTargets`.
            let destinations = self.destinations.list().await?;
            arka_domain::tasks::check_targets(plan.targets(), &source, &destinations)?;
            plan.update_source(source, &server, now)?;
        }
        if cmd.schedule.is_some() || cmd.misfire.is_some() {
            let schedule = match &cmd.schedule {
                Some(s) => s.parse()?,
                None => plan.schedule().clone(),
            };
            let misfire = cmd.misfire.map_or(plan.misfire_policy(), Into::into);
            plan.reschedule(schedule, misfire, now)?;
        }
        if let Some(options) = &cmd.options {
            let options = options.parse_keeping(plan.options())?;
            // Scripts need a server that can run commands (SDD §10.12).
            if !options.hooks().is_empty() {
                let server = load_server(&*self.servers, plan.server_id()).await?;
                arka_domain::tasks::check_hooks_on_server(options.hooks(), &server)?;
            }
            plan.change_options(options, now)?;
        }
        self.plans.save(&mut plan).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::tasks::{MisfirePolicy, Schedule};
    use futures::executor::block_on;

    use super::*;
    use crate::dto::AccessKindDto;
    use crate::error::ConflictKind;
    use crate::testing::{TestEnv, mysql_access};

    fn empty(id: PlanId) -> UpdatePlan {
        UpdatePlan {
            plan_id: id.to_string(),
            name: None,
            source: None,
            schedule: None,
            misfire: None,
            options: None,
        }
    }

    #[test]
    fn renames_and_reschedules() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let mut cmd = empty(plan.id());
        cmd.name = Some("tienda".into());
        cmd.schedule = Some(ScheduleInput::Interval { every_secs: 3600 });
        cmd.misfire = Some(MisfireInput::Skip);
        block_on(env.commands().dispatch(cmd)).unwrap();
        let stored = env.plan(plan.id());
        assert_eq!(stored.name().as_str(), "tienda");
        assert!(matches!(stored.schedule(), Schedule::Interval(_)));
        assert_eq!(stored.misfire_policy(), MisfirePolicy::Skip);
        assert_eq!(
            stored.repo_subdir(),
            plan.repo_subdir(),
            "folder never changes"
        );
    }

    #[test]
    fn resource_identity_and_names_are_protected() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        env.seed_db_plan(&server, "crm");
        let mut cmd = empty(plan.id());
        cmd.source = Some(SourceInput::Database {
            access: AccessKindDto::Mysql,
            database: "other".into(),
            tables: None,
            exclude_data: vec![],
            container: None,
            file: None,
        });
        let err = block_on(env.commands().dispatch(cmd)).unwrap_err();
        assert_eq!(
            err.message_key(),
            "errors.validation.resourceIdentityChanged"
        );
        let mut cmd = empty(plan.id());
        cmd.name = Some("crm".into());
        let err = block_on(env.commands().dispatch(cmd)).unwrap_err();
        assert_eq!(
            err,
            AppError::Conflict(ConflictKind::NameTaken("crm".into()))
        );
    }

    fn files_input(root: &str, exclude: &[&str], arkaignore: bool, gitignore: bool) -> SourceInput {
        SourceInput::Files {
            access: AccessKindDto::Sftp,
            root: root.into(),
            include: vec![],
            exclude: exclude.iter().map(|g| (*g).to_owned()).collect(),
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            respect_arkaignore: arkaignore,
            respect_gitignore: gitignore,
            docker_volume: None,
        }
    }

    #[test]
    fn changes_the_filters_and_ignore_files_of_a_files_task() {
        use arka_domain::tasks::Source;

        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![crate::testing::sftp_access(None)]);
        let plan = env.seed_files_plan(&server, "/var/www");
        let before = env.outbox.count("PlanUpdated");

        let mut cmd = empty(plan.id());
        cmd.source = Some(files_input("/var/www", &["cache/", "*.log"], false, true));
        block_on(env.commands().dispatch(cmd.clone())).unwrap();
        let stored = env.plan(plan.id());
        let Source::Files {
            exclude, selection, ..
        } = stored.source()
        else {
            panic!("still a files source");
        };
        let globs: Vec<_> = exclude.iter().map(ToString::to_string).collect();
        assert_eq!(globs, ["cache/", "*.log"]);
        assert!(!selection.respect_arkaignore());
        assert!(selection.respect_gitignore());
        assert_eq!(env.outbox.count("PlanUpdated"), before + 1, "audited");
        assert_eq!(stored.repo_subdir(), plan.repo_subdir());

        // The same filters again: nothing changes, nothing is audited.
        block_on(env.commands().dispatch(cmd)).unwrap();
        assert_eq!(env.outbox.count("PlanUpdated"), before + 1);

        // A bad glob is rejected before touching the task; the folder cannot change.
        let mut bad = empty(plan.id());
        bad.source = Some(files_input("/var/www", &["[unclosed"], true, false));
        assert!(block_on(env.commands().dispatch(bad)).is_err());
        let mut moved = empty(plan.id());
        moved.source = Some(files_input("/srv", &[], true, false));
        let err = block_on(env.commands().dispatch(moved)).unwrap_err();
        assert_eq!(
            err.message_key(),
            "errors.validation.resourceIdentityChanged"
        );
        assert_eq!(env.plan(plan.id()).source(), stored.source());
    }

    #[test]
    fn deleted_plan_is_not_found() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        block_on(env.commands().dispatch(crate::commands::DeletePlan {
            plan_id: plan.id().to_string(),
        }))
        .unwrap();
        let err = block_on(env.commands().dispatch(empty(plan.id()))).unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}

#[cfg(test)]
mod volume_tests {
    use arka_domain::inventory::AccessKind;
    use arka_domain::storage::{
        Destination, DestinationKind, DestinationLocation, DestinationName, RelativePath,
        VolumeUuid,
    };
    use arka_domain::tasks::{
        BackupOptions, BackupPlan, CronExpr, FileSelectionOptions, MisfirePolicy, NewPlan,
        PlanTarget, PlanTargets, RemotePath, RetentionPolicy, Schedule, Source, VolumeRef,
    };
    use arka_time::Timestamp;
    use futures::executor::block_on;

    use crate::commands::inputs::{SourceInput, VolumeRefInput};
    use crate::dto::AccessKindDto;
    use crate::error::AppError;
    use crate::ports::PlanRepository;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn a_source_moved_to_the_volume_of_its_destination_is_refused() {
        let env = TestEnv::new();
        let server = env.seed_server(
            "web-01",
            vec![arka_domain::inventory::Access::local(), mysql_access()],
        );
        let uuid = VolumeUuid::new("AAAA-0001").unwrap();
        let mut destination = Destination::add(
            arka_domain::shared::DestinationId::new(),
            DestinationName::new("Pendrive").unwrap(),
            DestinationKind::UsbStick,
            DestinationLocation::Volume {
                volume: uuid.clone(),
                root: RelativePath::root(),
                share: None,
            },
            Timestamp::now(),
        )
        .unwrap();
        destination.mark_connected(Timestamp::now()).unwrap();
        env.destinations.insert(destination.clone());
        let source = Source::Files {
            access: AccessKind::Local,
            root: RemotePath::new("/data").unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: Some(VolumeRef::new(uuid.clone(), RelativePath::root(), "Pendrive").unwrap()),
            selection: FileSelectionOptions::default(),
            docker_volume: None,
        };
        let mut plan = BackupPlan::create(
            NewPlan {
                id: arka_domain::shared::PlanId::new(),
                name: arka_domain::tasks::PlanName::new("files").unwrap(),
                source,
                schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
                misfire: MisfirePolicy::RunOnce,
                retention: RetentionPolicy::basic(),
                options: BackupOptions::default(),
            },
            &server,
            &[],
            Timestamp::now(),
        )
        .unwrap();
        plan.change_targets(
            PlanTargets::new(vec![PlanTarget::primary(destination.id())]).unwrap(),
            Timestamp::now(),
        )
        .unwrap();
        plan.pull_events();
        block_on(env.plans.save(&mut plan)).unwrap();

        // The same resource (kind, access, root) with the volume of the destination: the
        // identity does not change, but the source would copy the destination into itself.
        let err = block_on(env.commands().dispatch(super::UpdatePlan {
            plan_id: plan.id().to_string(),
            name: None,
            source: Some(SourceInput::Files {
                access: AccessKindDto::Local,
                root: "/data".into(),
                include: vec![],
                exclude: vec![],
                follow_symlinks: false,
                preserve_metadata: true,
                volume: Some(VolumeRefInput {
                    uuid: uuid.as_str().to_owned(),
                    relative_root: String::new(),
                    label: "Pendrive".into(),
                }),
                respect_arkaignore: true,
                respect_gitignore: false,
                docker_volume: None,
            }),
            schedule: None,
            misfire: None,
            options: None,
        }))
        .unwrap_err();
        assert_eq!(
            err,
            AppError::Validation(arka_domain::DomainError::SourceVolumeIsDestination)
        );
    }
}
