//! Daily operations (SDD §10.12–§10.14) in the composition root: the store, the e-mail, the power and
//! network adapter, the deferred runs, the hook runner, the report scheduler, the wake-up
//! planner and the snapshots of local volumes.

use std::sync::Arc;

use arka_application::context::{AppContext, FireCalendar};
use arka_application::daily::DailyContext;
use arka_application::daily::conditions::ConditionGate;
use arka_application::daily::email::{EmailAlerts, EmailChannel};
use arka_application::daily::hooks::HookRunner;
use arka_application::daily::ports::{
    DailyReader, DailyStore, DeferredRuns, EmailSender, PowerConditions, SourceSnapshots,
};
use arka_application::daily::report_service::ReportService;
use arka_application::ops::ports::{Notifier, WebhookClient};
use arka_application::ports::{Clock, SecretStore, SystemInfo};
use arka_domain::DomainEvent;
use arka_domain::execution::RunTrigger;
use arka_infrastructure::daily::{
    DAILY_TICK, FileSshConfig, HostPowerConditions, HostSourceSnapshots, ReportScheduler,
    SmtpEmailSender, SqliteDailyReader, SqliteDailyStore, WakePlanner,
};
use arka_infrastructure::events::EventEnvelope;
use arka_infrastructure::persistence::Persistence;
use arka_infrastructure::scheduling::Scheduler;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// The adapters built before the buses (the notification centre needs the e-mail).
pub struct DailyEarly {
    pub store: Arc<dyn DailyStore>,
    pub email: Arc<dyn EmailSender>,
    pub power: Arc<dyn PowerConditions>,
    pub deferred: Arc<DeferredRuns>,
    pub reader: Arc<dyn DailyReader>,
    pub snapshots: Arc<dyn SourceSnapshots>,
    /// E-mail as a channel of the alerts.
    pub channel: Arc<dyn EmailChannel>,
}

/// Builds the adapters. The SMTP client falls back to a disabled sender if TLS cannot be
/// set up (it never happens with the bundled roots).
#[must_use]
pub fn early(
    p: &Persistence,
    secrets: Arc<dyn SecretStore>,
    system: Arc<dyn SystemInfo>,
) -> DailyEarly {
    let store: Arc<dyn DailyStore> = Arc::new(SqliteDailyStore::new(p.db.clone()));
    let email: Arc<dyn EmailSender> = match SmtpEmailSender::new() {
        Ok(sender) => Arc::new(sender),
        Err(e) => {
            tracing::error!(error = %e, "e-mail unavailable");
            Arc::new(Disabled(e.to_string()))
        }
    };
    let channel: Arc<dyn EmailChannel> = Arc::new(EmailAlerts::new(
        store.clone(),
        email.clone(),
        secrets,
        system,
    ));
    DailyEarly {
        store,
        email,
        power: Arc::new(HostPowerConditions::new()),
        deferred: Arc::new(DeferredRuns::default()),
        reader: Arc::new(SqliteDailyReader::new(p.db.clone())),
        snapshots: Arc::new(HostSourceSnapshots),
        channel,
    }
}

/// An e-mail sender that always says why it cannot send.
struct Disabled(String);

#[async_trait::async_trait]
impl EmailSender for Disabled {
    async fn send(
        &self,
        _config: &arka_application::daily::ports::SmtpConfig,
        _message: &arka_application::daily::ports::EmailMessage,
    ) -> Result<(), arka_application::daily::ports::EmailError> {
        Err(arka_application::daily::ports::EmailError::Tls(
            self.0.clone(),
        ))
    }
}

/// What the context needs from the other parts of the backend.
pub struct DailyInputs {
    pub notifier: Arc<dyn Notifier>,
    pub webhook: Arc<dyn WebhookClient>,
    pub pause: Arc<dyn arka_application::background::ports::SchedulePauseStore>,
}

/// The context of the handlers.
#[must_use]
pub fn context(
    p: &Persistence,
    early: &DailyEarly,
    secrets: Arc<dyn SecretStore>,
    inputs: DailyInputs,
) -> DailyContext {
    DailyContext {
        store: early.store.clone(),
        power: early.power.clone(),
        deferred: early.deferred.clone(),
        email: early.email.clone(),
        reader: early.reader.clone(),
        ssh_config: Arc::new(FileSshConfig::standard()),
        hooks: HookRunner::new(
            arka_infrastructure::source_control::default_commands(),
            p.servers.clone(),
            secrets,
        ),
        pause: inputs.pause,
        notifier: inputs.notifier,
        webhook: inputs.webhook,
        activity: p.activity_log.clone(),
    }
}

/// The gate of the scheduler.
#[must_use]
pub fn gate(p: &Persistence, daily: &DailyContext) -> Arc<ConditionGate> {
    Arc::new(ConditionGate::new(
        p.plans.clone(),
        daily.store.clone(),
        daily.power.clone(),
    ))
}

/// Starts the report scheduler, the wake-up planner and the listener that forgets a
/// deferred copy when the user copies by hand.
pub fn start(
    ctx: &AppContext,
    daily: &DailyContext,
    scheduler: Arc<Scheduler>,
    calendar: Arc<dyn FireCalendar>,
    clock: Arc<dyn Clock>,
    mut events: broadcast::Receiver<EventEnvelope>,
    cancel: &CancellationToken,
) -> Vec<JoinHandle<()>> {
    let report = ReportScheduler {
        service: ReportService::new(ctx, daily),
        store: daily.store.clone(),
        activity: daily.activity.clone(),
        clock: clock.clone(),
    }
    .spawn(DAILY_TICK, cancel.clone());
    let wake = Arc::new(WakePlanner {
        plans: ctx.plans.clone(),
        calendar,
        store: daily.store.clone(),
        power: daily.power.clone(),
        clock,
        scheduled: tokio::sync::Mutex::new(None),
    })
    .spawn(DAILY_TICK, cancel.clone());
    let stop = cancel.clone();
    let manual = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                received = events.recv() => match received {
                    Ok(envelope) => {
                        if let DomainEvent::RunQueued { plan_id, trigger: RunTrigger::Manual, .. } = envelope.event.as_ref() {
                            scheduler.clear_deferred(*plan_id);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    });
    vec![report, wake, manual]
}
