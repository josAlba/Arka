//! Tests of the daily operations with fakes: scripts in the pipeline, settings, e-mail,
//! report, calendar, conditions and the import of `~/.ssh/config`.

use std::time::Duration;

use arka_domain::DomainEvent;
use arka_domain::execution::{RunPhase, RunState};
use arka_domain::inventory::{AccessKind, ServerHealth};
use arka_domain::ops::{AlertEvent, AlertKind, AlertSubject, Severity};
use arka_domain::shared::{AlertId, RunId};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, CronExpr, HookCommand, HookFailurePolicy, HookStage, PlanHooks,
    RetentionPolicy, Schedule,
};
use arka_time::SignedDuration;
use futures::executor::block_on;
use pretty_assertions::assert_eq;
use tokio_util::sync::CancellationToken;

use super::commands::{
    ImportSshHosts, SendReportNow, SetEmailPassword, TestEmail, TestHook, UpdateDailySettings,
};
use super::dto::{
    EmailSecurityDto, EmailServerInput, HookFailureDto, HookInput, HookStageDto, ReportScheduleDto,
    RunConditionsInput, SshHostStatusDto, SshImportItem, UnmetConditionDto,
};
use super::ports::{DailyStore, EmailError, SshConfigScan, SshHostEntry, SshJumpEntry};
use super::queries::{
    CheckRunConditions, GetCalendar, GetDailySettings, GetWeeklyReport, PreviewRetime,
    PreviewSshImport,
};
use super::testing::{DailyFakes, HookAnswer};
use crate::dto::timestamp;
use crate::execution::RunOutcome;
use crate::ops::notifications::NotificationCenter;
use crate::ports::{PlanRepository, SettingsRepository};
use crate::testing::{TestEnv, mysql_access, sftp_access};

fn hook(stage: HookStage, program: &str, args: &[&str], policy: HookFailurePolicy) -> HookCommand {
    HookCommand::new(
        stage,
        program,
        args.iter().map(|s| (*s).to_owned()).collect(),
        Duration::from_secs(30),
        policy,
    )
    .unwrap()
}

/// A database plan on a server with SSH (where its scripts run).
fn env_with_hooks(hooks: PlanHooks) -> (TestEnv, DailyFakes, BackupPlan) {
    let env = TestEnv::new();
    let server = env.seed_server(
        "web-01",
        vec![
            mysql_access(),
            sftp_access(Some(crate::testing::FINGERPRINT)),
        ],
    );
    env.secrets.insert("arka/web-01/mysql", "pw");
    env.secrets.insert("arka/web-01/sftp", "pw");
    let plan = env.seed_db_plan_with(
        &server,
        "shop",
        RetentionPolicy::basic(),
        BackupOptions::default().with_hooks(hooks),
    );
    let fakes = DailyFakes::new(&env);
    (env, fakes, plan)
}

fn both(policy: HookFailurePolicy) -> PlanHooks {
    PlanHooks {
        before: Some(hook(
            HookStage::Before,
            "maintenance",
            &["on", "{plan}", "{server}", "{run_id}"],
            policy,
        )),
        after: Some(hook(
            HookStage::After,
            "maintenance",
            &["off", "{outcome}"],
            HookFailurePolicy::WarnAndContinue,
        )),
    }
}

fn execute(
    env: &TestEnv,
    fakes: &DailyFakes,
    plan: &BackupPlan,
    cancel: CancellationToken,
) -> (RunId, RunOutcome) {
    let id = env.queue_run(plan);
    (
        id,
        block_on(fakes.pipeline(env).execute(id, cancel)).unwrap(),
    )
}

fn programs(fakes: &DailyFakes) -> Vec<Vec<String>> {
    fakes.commands.calls().into_iter().map(|c| c.2).collect()
}

#[test]
fn scripts_run_before_and_after_a_correct_copy() {
    let (env, fakes, plan) = env_with_hooks(both(HookFailurePolicy::AbortRun));
    let (id, outcome) = execute(&env, &fakes, &plan, CancellationToken::new());
    assert!(
        matches!(outcome, RunOutcome::Succeeded { .. }),
        "{outcome:?}"
    );
    let calls = fakes.commands.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, AccessKind::Sftp, "through SSH");
    assert_eq!(calls[0].1, "maintenance");
    assert_eq!(calls[0].2, vec!["on", "shop", "web-01", &id.to_string()]);
    assert_eq!(calls[0].3, Duration::from_secs(30));
    assert_eq!(calls[1].2, vec!["off", "succeeded"]);
}

#[test]
fn the_script_after_runs_when_the_copy_fails() {
    let (env, fakes, plan) = env_with_hooks(both(HookFailurePolicy::AbortRun));
    env.dumper.fail_next_dump(crate::ports::ConnectorError::new(
        crate::ports::ConnectorErrorKind::Auth,
        "denied",
    ));
    let (_, outcome) = execute(&env, &fakes, &plan, CancellationToken::new());
    assert!(matches!(outcome, RunOutcome::Failed(_)), "{outcome:?}");
    assert_eq!(programs(&fakes)[1], vec!["off", "failed"]);
}

#[test]
fn the_script_after_runs_when_the_copy_is_cancelled() {
    let (env, fakes, plan) = env_with_hooks(both(HookFailurePolicy::AbortRun));
    let token = CancellationToken::new();
    env.runs
        .cancel_on_phase(RunPhase::Extracting, token.clone());
    let (id, outcome) = execute(&env, &fakes, &plan, token);
    assert_eq!(outcome, RunOutcome::Cancelled);
    assert_eq!(env.run(id).state(), RunState::Cancelled);
    assert_eq!(programs(&fakes)[1], vec!["off", "cancelled"]);
}

#[test]
fn a_failing_script_before_aborts_without_extracting_and_still_runs_the_one_after() {
    let (env, fakes, plan) = env_with_hooks(both(HookFailurePolicy::AbortRun));
    fakes
        .commands
        .answer("maintenance", HookAnswer::Exit(3, "no se pudo\n".into()));
    let (id, outcome) = execute(&env, &fakes, &plan, CancellationToken::new());
    let RunOutcome::Failed(error) = outcome else {
        panic!("expected a failure");
    };
    assert_eq!(error.code().as_str(), "HookFailed");
    assert!(error.message().contains("código 3"), "{}", error.message());
    assert!(!error.is_transient(), "not retried");
    assert_eq!(env.dumper.dumps(), 0, "nothing extracted");
    assert_eq!(fakes.commands.calls().len(), 2, "the one after too");
    assert_eq!(env.run(id).attempt(), 1);
}

#[test]
fn a_failing_script_with_warn_and_continue_only_warns() {
    let (env, fakes, plan) = env_with_hooks(both(HookFailurePolicy::WarnAndContinue));
    fakes.commands.answer("maintenance", HookAnswer::Timeout);
    let (_, outcome) = execute(&env, &fakes, &plan, CancellationToken::new());
    let RunOutcome::Succeeded { warnings, .. } = outcome else {
        panic!("expected a success, got {outcome:?}");
    };
    assert_eq!(warnings, 1, "the timeout is a warning of the version");
}

#[test]
fn without_a_runner_a_plan_with_scripts_fails_at_preparing() {
    let (env, _fakes, plan) = env_with_hooks(both(HookFailurePolicy::WarnAndContinue));
    let id = env.queue_run(&plan);
    let outcome = block_on(env.pipeline().execute(id, CancellationToken::new())).unwrap();
    let RunOutcome::Failed(error) = outcome else {
        panic!("expected a failure");
    };
    assert_eq!(error.code().as_str(), "HookUnavailable");
}

#[test]
fn a_plan_without_scripts_runs_none() {
    let (env, fakes, plan) = env_with_hooks(PlanHooks::NONE);
    let (_, outcome) = execute(&env, &fakes, &plan, CancellationToken::new());
    assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    assert!(fakes.commands.calls().is_empty());
}

#[test]
fn scripts_need_a_server_that_runs_commands() {
    let env = TestEnv::new();
    let server = env.seed_server("db-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "crm");
    let fakes = DailyFakes::new(&env);
    let options = crate::commands::inputs::OptionsInput {
        hooks: Some(super::dto::HooksInput {
            before: Some(HookInput {
                program: "true".into(),
                args: vec![],
                timeout_secs: None,
                on_failure: HookFailureDto::AbortRun,
            }),
            after: None,
        }),
        ..Default::default()
    };
    let err = block_on(env.commands().dispatch(crate::commands::UpdatePlan {
        plan_id: plan.id().to_string(),
        name: None,
        source: None,
        schedule: None,
        misfire: None,
        options: Some(options),
    }))
    .unwrap_err();
    assert!(err.to_string().contains("hook_access"), "{err}");
    // "Probar" says so too.
    let tested = block_on(fakes.commands(&env).dispatch(TestHook {
        server_id: server.id().to_string(),
        stage: HookStageDto::Before,
        hook: HookInput {
            program: "true".into(),
            args: vec![],
            timeout_secs: None,
            on_failure: HookFailureDto::AbortRun,
        },
        plan_name: None,
    }))
    .unwrap();
    assert!(!tested.ok);
    assert!(tested.error.is_some());
}

#[test]
fn changing_the_scripts_is_audited() {
    let (env, _fakes, plan) = env_with_hooks(PlanHooks::NONE);
    let options = crate::commands::inputs::OptionsInput {
        hooks: Some(super::dto::HooksInput {
            before: None,
            after: Some(HookInput {
                program: "/usr/bin/logger".into(),
                args: vec!["copia {outcome}".into()],
                timeout_secs: Some(10),
                on_failure: HookFailureDto::WarnAndContinue,
            }),
        }),
        ..Default::default()
    };
    block_on(env.commands().dispatch(crate::commands::UpdatePlan {
        plan_id: plan.id().to_string(),
        name: None,
        source: None,
        schedule: None,
        misfire: None,
        options: Some(options),
    }))
    .unwrap();
    let audited = env.outbox.events().into_iter().any(|e| {
        matches!(e, DomainEvent::PlanHooksChanged { after: Some(ref a), before: None, .. }
            if a == "/usr/bin/logger 'copia {outcome}'")
    });
    assert!(audited);
    let stored = env.plan(plan.id());
    assert!(stored.options().hooks().after.is_some());
}

#[test]
fn probar_runs_the_script_with_sample_values_and_caps_its_output() {
    let (env, fakes, plan) = env_with_hooks(PlanHooks::NONE);
    let big = "x".repeat(HookCommand::MAX_OUTPUT + 100);
    fakes.commands.answer("echo", HookAnswer::Exit(0, big));
    let out = block_on(fakes.commands(&env).dispatch(TestHook {
        server_id: env.plan(plan.id()).server_id().to_string(),
        stage: HookStageDto::After,
        hook: HookInput {
            program: "echo".into(),
            args: vec!["{plan}".into(), "{outcome}".into(), "{run_id}".into()],
            timeout_secs: Some(5),
            on_failure: HookFailureDto::WarnAndContinue,
        },
        plan_name: Some("tienda".into()),
    }))
    .unwrap();
    assert!(out.ok);
    assert!(out.truncated);
    assert_eq!(out.output.len(), HookCommand::MAX_OUTPUT);
    assert_eq!(programs(&fakes)[0], vec!["tienda", "succeeded", "test"]);
    // A secret in the arguments is refused before anything runs.
    let err = block_on(fakes.commands(&env).dispatch(TestHook {
        server_id: env.plan(plan.id()).server_id().to_string(),
        stage: HookStageDto::Before,
        hook: HookInput {
            program: "mysql".into(),
            args: vec!["--password=hunter2".into()],
            timeout_secs: None,
            on_failure: HookFailureDto::AbortRun,
        },
        plan_name: None,
    }))
    .unwrap_err();
    assert!(err.to_string().contains("hook_secret"), "{err}");
}

// --- Conditions --------------------------------------------------------------------------------

#[test]
fn check_run_conditions_says_why_not() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let fakes = DailyFakes::new(&env);
    fakes.power.on_battery(true);
    let q = fakes.queries(&env);
    let check = block_on(q.ask(CheckRunConditions {
        plan_id: plan.id().to_string(),
    }))
    .unwrap();
    assert!(!check.met);
    assert_eq!(check.unmet, Some(UnmetConditionDto::OnBattery));
    assert!(!check.own);
    fakes.power.on_battery(false);
    let check = block_on(q.ask(CheckRunConditions {
        plan_id: plan.id().to_string(),
    }))
    .unwrap();
    assert!(check.met);
}

#[test]
fn settings_are_validated_saved_and_audited() {
    let env = TestEnv::new();
    let fakes = DailyFakes::new(&env);
    let bus = fakes.commands(&env);
    let mut report = ReportScheduleDto::from(&super::ports::ReportSchedule::default());
    report.weekday = 9;
    assert!(
        block_on(bus.dispatch(UpdateDailySettings {
            report: Some(report.clone()),
            ..Default::default()
        }))
        .is_err()
    );
    report.weekday = 5;
    report.email = true;
    block_on(bus.dispatch(UpdateDailySettings {
        conditions: Some(RunConditionsInput {
            ac_power_only: false,
            avoid_metered: true,
            ssids: vec![" Casa ".into()],
        }),
        wake_for_copies: Some(true),
        report: Some(report),
        email: Some(EmailServerInput {
            host: "smtp.example.com".into(),
            port: 587,
            security: EmailSecurityDto::Starttls,
            user: Some("ana".into()),
            from: "arka@example.com".into(),
            to: vec!["ana@example.com".into()],
        }),
        ..Default::default()
    }))
    .unwrap();
    block_on(bus.dispatch(SetEmailPassword {
        password: Some("app-password".into()),
    }))
    .unwrap();
    let stored = block_on(fakes.store.settings()).unwrap();
    assert_eq!(stored.conditions.ssids(), ["Casa"]);
    assert!(stored.wake_for_copies);
    assert_eq!(stored.report.weekday, 5);
    let email = stored.email.unwrap();
    assert!(email.password.is_some(), "a reference, not the password");
    assert_eq!(
        env.secrets
            .get_sync(super::commands::EMAIL_PASSWORD_REF)
            .as_deref(),
        Some("app-password")
    );
    assert_eq!(fakes.ops.activity.keys().len(), 1);
    let dto = block_on(fakes.queries(&env).ask(GetDailySettings {})).unwrap();
    assert!(dto.email.unwrap().password_set);
    assert!(dto.next_report_at.is_some());
    assert!(dto.capabilities.battery);
}

#[test]
fn the_test_email_goes_to_the_recipients_or_says_why_not() {
    let env = TestEnv::new();
    let fakes = DailyFakes::new(&env);
    let bus = fakes.commands(&env);
    assert_eq!(
        block_on(bus.dispatch(TestEmail {})).unwrap_err().code(),
        "not_found"
    );
    block_on(bus.dispatch(UpdateDailySettings {
        email: Some(EmailServerInput {
            host: "smtp.example.com".into(),
            port: 465,
            security: EmailSecurityDto::Tls,
            user: None,
            from: "arka@example.com".into(),
            to: vec!["ana@example.com".into(), "ops@example.com".into()],
        }),
        ..Default::default()
    }))
    .unwrap();
    let sent = block_on(bus.dispatch(TestEmail {})).unwrap();
    assert_eq!(sent.len(), 2);
    let (host, message) = fakes.email.sent().remove(0);
    assert_eq!(host, "smtp.example.com");
    assert!(message.subject.contains("prueba"));
    fakes.email.fail_with(EmailError::Auth("535".into()));
    let err = block_on(bus.dispatch(TestEmail {})).unwrap_err();
    assert_eq!(err.code(), "connector");
    assert!(err.to_string().contains("email_auth"), "{err}");
}

/// E-mail is one more channel of the alerts, with the throttle of the centre: a storm of
/// failures sends one e-mail at once and one grouped e-mail when the window closes.
#[test]
fn alert_emails_follow_the_throttle() {
    let env = TestEnv::new();
    let fakes = DailyFakes::new(&env);
    block_on(fakes.commands(&env).dispatch(UpdateDailySettings {
        email: Some(EmailServerInput {
            host: "smtp.example.com".into(),
            port: 587,
            security: EmailSecurityDto::Starttls,
            user: None,
            from: "arka@example.com".into(),
            to: vec!["ana@example.com".into()],
        }),
        ..Default::default()
    }))
    .unwrap();
    // System notifications off for failures: the e-mail preference still applies.
    let mut settings = block_on(env.settings.get()).unwrap();
    settings.notifications.run_failed = false;
    block_on(env.settings.save(&settings)).unwrap();
    let center = NotificationCenter::new(fakes.ops.notification_deps(&env)).with_email(
        std::sync::Arc::new(super::email::EmailAlerts::new(
            fakes.store.clone(),
            fakes.email.clone(),
            env.secrets.clone(),
            env.ctx.system.clone(),
        )),
    );
    for plan in ["shop", "crm", "web", "blog"] {
        let event = DomainEvent::Alert(AlertEvent::AlertRaised {
            alert_id: AlertId::new(),
            kind: AlertKind::RunFailed,
            severity: Severity::Critical,
            subject: AlertSubject::Server(arka_domain::shared::ServerId::new()),
            params: [
                ("planName", plan),
                ("serverName", "web-01"),
                ("message", "x"),
            ]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
            occurred_at: env.clock.now(),
        });
        block_on(center.on_event(&event));
    }
    assert_eq!(fakes.email.sent().len(), 1, "the first at once");
    assert!(
        fakes.ops.notifier.shown().is_empty(),
        "system notifications are off"
    );
    env.clock.advance(SignedDuration::from_mins(3));
    block_on(center.tick());
    let sent = fakes.email.sent();
    assert_eq!(sent.len(), 2, "the rest grouped");
    assert!(
        sent[1].1.subject.contains("(3 veces)"),
        "{}",
        sent[1].1.subject
    );
    assert!(sent[1].1.text.contains("arka://"));
}

// --- Report --------------------------------------------------------------------------------

#[test]
fn the_report_query_and_send_now() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let fakes = DailyFakes::new(&env);
    let now = env.clock.now();
    fakes
        .reader
        .runs
        .lock()
        .unwrap()
        .push(super::ports::RunSpan {
            run_id: RunId::new(),
            plan_id: plan.id(),
            server_id: server.id(),
            started_at: now - SignedDuration::from_hours(2),
            finished_at: Some(now - SignedDuration::from_hours(1)),
            outcome: super::ports::SpanOutcome::Failed,
            stored_bytes: None,
        });
    let report = block_on(fakes.queries(&env).ask(GetWeeklyReport::default())).unwrap();
    assert_eq!(report.runs.failed, 1);
    assert!(!report.all_good);
    assert_eq!(report.to, timestamp(now));
    assert_eq!(
        report.from,
        timestamp(now - SignedDuration::from_hours(168))
    );
    // Notification on (default), webhook and e-mail not configured: they fail and say so.
    let mut settings = block_on(fakes.store.settings()).unwrap();
    settings.report.email = true;
    block_on(fakes.store.save_settings(&settings)).unwrap();
    let errors = block_on(fakes.commands(&env).dispatch(SendReportNow {})).unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("email"));
    let shown = fakes.ops.notifier.shown();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].title.starts_with("Arka · informe"));
}

// --- Calendar ------------------------------------------------------------------------------

#[test]
fn the_calendar_of_a_day_with_overlaps_and_a_retime() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let mut shop = env.seed_db_plan(&server, "shop");
    let mut crm = env.seed_db_plan(&server, "crm");
    let now = env.clock.now();
    for (plan, cron) in [(&mut shop, "0 5 * * *"), (&mut crm, "10 5 * * *")] {
        plan.reschedule(
            Schedule::Cron(CronExpr::new(cron).unwrap()),
            plan.misfire_policy(),
            now,
        )
        .unwrap();
        block_on(env.plans.save(plan)).unwrap();
    }
    // The read model of the schematic, as the projector would leave it.
    let mut row = crate::testing::server_row("web-01", ServerHealth::Online);
    row.id = server.id();
    let resources = [&shop, &crm]
        .into_iter()
        .map(|plan| {
            let mut r = crate::testing::resource_row(&row, plan.name().as_str());
            r.plan_id = plan.id();
            r.plan_name = plan.name().as_str().to_owned();
            r.schedule = plan.schedule().clone();
            r
        })
        .collect();
    env.reader.set(vec![row], resources);
    let fakes = DailyFakes::new(&env);
    fakes
        .reader
        .averages
        .lock()
        .unwrap()
        .insert(shop.id(), Duration::from_secs(30 * 60));
    let from = now - SignedDuration::from_hours(3);
    let to = now + SignedDuration::from_hours(21);
    let calendar = block_on(fakes.queries(&env).ask(GetCalendar {
        from: timestamp(from),
        to: timestamp(to),
    }))
    .unwrap();
    assert_eq!(calendar.plans.len(), 2);
    let shop_dto = calendar
        .plans
        .iter()
        .find(|p| p.plan_name == "shop")
        .unwrap();
    assert_eq!(shop_dto.average_secs, 1800);
    assert!(!shop_dto.estimated);
    assert_eq!(shop_dto.retime, super::dto::RetimeSupportDto::Drag);
    assert_eq!(calendar.blocks.len(), 2, "one per task in the next 24 h");
    assert!(
        calendar
            .overlaps
            .iter()
            .any(|o| o.kind == "server" && o.plan_ids.len() == 2),
        "{:?}",
        calendar.overlaps
    );
    assert!(calendar.bands.iter().any(|b| b.kind == "verification"));
    // Dragging shop's 05:00 to 06:30 the same day.
    let start = calendar
        .blocks
        .iter()
        .find(|b| b.plan_id == shop.id().to_string())
        .unwrap()
        .start
        .clone();
    let start_at = arka_time::parse(&start).unwrap();
    let preview = block_on(fakes.queries(&env).ask(PreviewRetime {
        plan_id: shop.id().to_string(),
        from: timestamp(start_at),
        to: timestamp(start_at + SignedDuration::from_mins(90)),
    }))
    .unwrap();
    assert!(preview.supported);
    assert_eq!(preview.next.len(), 5);
    assert!(preview.cron.unwrap().contains(" * * *"));
}

// --- ~/.ssh/config -------------------------------------------------------------------------

#[test]
fn importing_hosts_of_the_ssh_config() {
    let env = TestEnv::new();
    env.seed_server("db-01", vec![mysql_access()]);
    let fakes = DailyFakes::new(&env);
    *fakes.ssh.scan.lock().unwrap() = SshConfigScan {
        path: "~/.ssh/config".into(),
        found: true,
        hosts: vec![
            SshHostEntry {
                alias: "web".into(),
                host_name: Some("web.example.com".into()),
                user: Some("deploy".into()),
                port: Some(2222),
                identity_file: Some("~/.ssh/id_web".into()),
                proxy_jump: Some("bastion".into()),
                jump: Some(SshJumpEntry {
                    host: "bastion.example.com".into(),
                    port: 2222,
                    user: Some("jump".into()),
                    identity_file: Some("~/.ssh/id_jump".into()),
                }),
                file: "~/.ssh/config".into(),
                line: 1,
            },
            SshHostEntry {
                alias: "db-01".into(),
                host_name: Some("10.0.0.9".into()),
                user: None,
                port: None,
                identity_file: None,
                proxy_jump: Some("bastion".into()),
                jump: None,
                file: "~/.ssh/config".into(),
                line: 7,
            },
        ],
        skipped: vec![],
    };
    let preview = block_on(fakes.queries(&env).ask(PreviewSshImport {})).unwrap();
    assert!(preview.agent_available);
    assert_eq!(preview.hosts[0].status, SshHostStatusDto::New);
    assert_eq!(preview.hosts[1].status, SshHostStatusDto::ExistsByName);
    assert_eq!(preview.hosts[1].suggested_name, "db-01 (2)");
    assert_eq!(preview.hosts[1].user.as_deref(), Some("ana"));
    let result = block_on(fakes.commands(&env).dispatch(ImportSshHosts {
        hosts: vec![
            SshImportItem {
                alias: "web".into(),
                name: "web".into(),
                group_id: None,
            },
            SshImportItem {
                alias: "db-01".into(),
                name: "db-01".into(),
                group_id: None,
            },
            SshImportItem {
                alias: "nope".into(),
                name: "nope".into(),
                group_id: None,
            },
        ],
    }))
    .unwrap();
    assert_eq!(result.created.len(), 1);
    assert_eq!(result.skipped.len(), 2, "{:?}", result.skipped);
    let created = env
        .servers
        .all()
        .into_iter()
        .find(|s| s.name().as_str() == "web")
        .unwrap();
    let sftp = created.access(AccessKind::Sftp).unwrap();
    let jump = sftp
        .sftp_jump()
        .expect("the imported access jumps through the bastion");
    let e = jump.endpoint().unwrap();
    assert_eq!(e.host.to_string(), "bastion.example.com");
    assert_eq!(e.port.get(), 2222);
    assert_eq!(e.user.as_str(), "jump");
    assert_eq!(fakes.ops.activity.keys().len(), 1);
}

#[test]
fn deferred_runs_are_listed() {
    let env = TestEnv::new();
    let fakes = DailyFakes::new(&env);
    let now = env.clock.now();
    fakes.deferred.set(super::ports::DeferredRun {
        plan_id: arka_domain::shared::PlanId::new(),
        fire_time: now,
        reason: arka_domain::tasks::UnmetCondition::OtherNetwork,
        since: now,
        next_check: now + SignedDuration::from_mins(5),
        until: None,
    });
    let list = block_on(fakes.queries(&env).ask(super::queries::ListDeferredRuns {})).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].reason, UnmetConditionDto::OtherNetwork);
}
