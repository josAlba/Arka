//! The operations context in the composition root (SDD §10.8): its ports, the notification
//! centre (SDD §10.10: the `AlertEngine` turns the domain events into alerts, and the alerts
//! that open or repeat into notifications) and the periodic verification. Independent of
//! Tauri: the system notifications come in through [`SystemNotifications`].

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use arka_application::AppError;
use arka_application::bus::{CommandBus, TransactionScope};
use arka_application::dto::ReadModelInvalidatedEvent;
use arka_application::ops::OpsContext;
use arka_application::ops::alerts::engine::{AlertEngine, AlertEngineDeps};
use arka_application::ops::alerts::ports::AlertSignalSink;
use arka_application::ops::dto::{AppNotificationDto, VersionIntegrityDto};
use arka_application::ops::notifications::{NotificationCenter, NotificationDeps};
use arka_application::ops::ports::{
    Notification, NotificationTarget, Notifier, NotifyError, VerificationRunner,
};
use arka_application::ports::{Clock, SecretStore, Settings, SystemInfo};
use arka_domain::ops::AlertSignal;
use arka_domain::shared::VersionId;
use arka_infrastructure::alerts::{SqliteAlertReader, SqliteAlertRepository};
use arka_infrastructure::config_xml::{AgeConfigCipher, XmlConfigCodec};
use arka_infrastructure::events::EventEnvelope;
use arka_infrastructure::ops::{
    HttpWebhookClient, VerificationDeps, VerificationService, VerifyDispatcher, VolumeScanner,
    VolumeVerifier,
};
use arka_infrastructure::persistence::Persistence;
use arka_infrastructure::repository::VolumeDestination;
use async_trait::async_trait;
use tokio::sync::{Notify, broadcast};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::events::{UiEmitter, UiEvent};

/// Shows notifications of the operating system (the Tauri notification plugin in the app).
pub trait SystemNotifications: Send + Sync {
    /// Shows a notification with this id (a click reports it back, see [`NotificationTargets`]).
    fn show(&self, id: i32, title: &str, body: &str) -> Result<(), String>;
}

/// Where a click on each shown notification goes (the last 200).
#[derive(Debug, Default)]
pub struct NotificationTargets {
    next: AtomicI32,
    shown: Mutex<VecDeque<(i32, NotificationTarget)>>,
}

impl NotificationTargets {
    const KEEP: usize = 200;

    /// A new notification id, remembering its target.
    pub fn remember(&self, target: Option<NotificationTarget>) -> i32 {
        let id = self.next.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        if let Some(target) = target {
            let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            shown.push_back((id, target));
            while shown.len() > Self::KEEP {
                shown.pop_front();
            }
        }
        id
    }

    /// The target of a clicked notification.
    pub fn take(&self, id: i32) -> Option<NotificationTarget> {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let index = shown.iter().position(|(i, _)| *i == id)?;
        shown.remove(index).map(|(_, target)| target)
    }
}

/// The [`Notifier`] of the app: `app://notification` to the UI (it toasts it) and a system
/// notification when there is a [`SystemNotifications`].
pub struct AppNotifier {
    emitter: Arc<dyn UiEmitter>,
    system: Option<Arc<dyn SystemNotifications>>,
    targets: Arc<NotificationTargets>,
}

#[async_trait]
impl Notifier for AppNotifier {
    async fn notify(&self, notification: &Notification) -> Result<(), NotifyError> {
        self.emitter
            .emit(UiEvent::AppNotification(AppNotificationDto::from(
                notification,
            )));
        if let Some(system) = &self.system {
            let id = self.targets.remember(notification.target);
            system
                .show(id, &notification.title, &notification.body)
                .map_err(NotifyError::Unavailable)?;
        }
        Ok(())
    }
}

/// The command bus, bound once it exists (the verification service and the bus need each
/// other).
#[derive(Default)]
pub struct LateDispatcher(OnceLock<Arc<CommandBus>>);

#[async_trait]
impl VerifyDispatcher for LateDispatcher {
    async fn verify(&self, version: VersionId) -> Result<VersionIntegrityDto, AppError> {
        let bus = self
            .0
            .get()
            .ok_or_else(|| AppError::Unavailable("the command bus is not ready".into()))?;
        VerifyDispatcher::verify(&**bus, version).await
    }
}

/// The command bus for the alert engine, bound once it exists.
#[derive(Default)]
pub struct LateAlertSink(OnceLock<Arc<CommandBus>>);

impl LateAlertSink {
    fn bus(&self) -> Result<&Arc<CommandBus>, AppError> {
        self.0
            .get()
            .ok_or_else(|| AppError::Unavailable("the command bus is not ready".into()))
    }
}

#[async_trait]
impl AlertSignalSink for LateAlertSink {
    async fn apply(&self, signals: Vec<AlertSignal>) -> Result<(), AppError> {
        AlertSignalSink::apply(&**self.bus()?, signals).await
    }

    async fn purge(&self, older_than_days: u32) -> Result<(), AppError> {
        AlertSignalSink::purge(&**self.bus()?, older_than_days).await
    }
}

/// How often the grouped notifications are flushed.
const NOTIFICATION_TICK: Duration = Duration::from_secs(10);

/// The operations context of a running backend.
pub struct OpsRuntime {
    pub ctx: OpsContext,
    /// Shows a notification (the system one and `app://notification`).
    pub notifier: Arc<dyn Notifier>,
    pub verification: Arc<VerificationService>,
    pub center: Arc<NotificationCenter>,
    /// The notification centre: alerts from the domain events (SDD §10.10).
    pub alerts: Arc<AlertEngine>,
    alert_sink: Arc<LateAlertSink>,
    pub targets: Arc<NotificationTargets>,
    /// Purges the run logs right away (their days changed).
    pub rotation: Arc<Notify>,
    dispatcher: Arc<LateDispatcher>,
}

/// What [`prepare`] needs besides the persistence.
pub struct OpsInputs {
    pub destination: Arc<VolumeDestination>,
    /// The stores of the destinations: `RebuildCatalog` scans every connected one.
    pub stores: Arc<dyn arka_application::storage::ports::DestinationStores>,
    pub secrets: Arc<dyn SecretStore>,
    pub system: Arc<dyn SystemInfo>,
    pub clock: Arc<dyn Clock>,
    pub emitter: Arc<dyn UiEmitter>,
    pub notifications: Option<Arc<dyn SystemNotifications>>,
    pub scope: Arc<dyn TransactionScope>,
    /// E-mail as one more channel of the alerts (SDD §10.14).
    pub email: Option<Arc<dyn arka_application::daily::email::EmailChannel>>,
    /// The general run conditions, exported with the settings (SDD §9.5).
    pub daily: Arc<dyn arka_application::daily::ports::DailyStore>,
    /// `RebuildCatalog` also finds the trees of the deduplicated versions (ADR-013 §7).
    pub dedup: Arc<dyn arka_application::storage::dedup::DedupRepositories>,
    /// The unlocked identities: `RebuildCatalog` describes the encrypted copies of an
    /// unlocked destination that its catalog does not (issue #27).
    pub keys: Arc<arka_application::storage::crypto::DestinationKeys>,
}

/// Builds the ports of the operations context (before the buses).
#[must_use]
pub fn prepare(p: &Persistence, inputs: OpsInputs) -> OpsRuntime {
    let dispatcher = Arc::new(LateDispatcher::default());
    let emitter = inputs.emitter.clone();
    let verification = Arc::new(
        VerificationService::new(VerificationDeps {
            catalog: p.versions.clone(),
            runs: p.runs.clone(),
            settings: p.settings.clone(),
            log: p.settings.clone(),
            activity: p.activity_log.clone(),
            dispatcher: dispatcher.clone(),
            clock: inputs.clock.clone(),
        })
        .with_progress_observer(Arc::new(move || {
            emitter.emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                // The Settings screen shows the pass in flight.
                keys: vec![vec!["settings".to_owned()], vec!["verification".to_owned()]],
            }));
        })),
    );
    let webhook = Arc::new(HttpWebhookClient::default());
    let targets = Arc::new(NotificationTargets::default());
    let notifier: Arc<dyn Notifier> = Arc::new(AppNotifier {
        emitter: inputs.emitter.clone(),
        system: inputs.notifications.clone(),
        targets: targets.clone(),
    });
    let center = NotificationCenter::new(NotificationDeps {
        settings: p.settings.clone(),
        servers: p.servers.clone(),
        plans: p.plans.clone(),
        secrets: inputs.secrets.clone(),
        notifier: notifier.clone(),
        webhook: webhook.clone(),
        system: inputs.system.clone(),
        clock: inputs.clock.clone(),
    });
    let center = Arc::new(match inputs.email {
        Some(email) => center.with_email(email),
        None => center,
    });
    let alerts = Arc::new(SqliteAlertRepository::new(p.db.clone()));
    let scratch = inputs.destination.config().staging_root.join("decrypted");
    let ctx = OpsContext {
        verifier: Arc::new(VolumeVerifier::new(inputs.destination.clone())),
        verification: verification.clone(),
        scanner: Arc::new(
            arka_infrastructure::storage::DestinationsScanner::new(
                Arc::new(VolumeScanner::new(inputs.destination)),
                p.destinations.clone(),
                inputs.stores.clone(),
            )
            .with_dedup(inputs.dedup.clone(), p.plans.clone())
            .with_keys(inputs.keys.clone(), scratch),
        ),
        catalog: p.versions.clone(),
        codec: Arc::new(XmlConfigCodec),
        cipher: Arc::new(AgeConfigCipher::new()),
        webhook,
        activity: p.activity_log.clone(),
        scope: inputs.scope,
        alerts: alerts.clone(),
        alert_reader: Arc::new(SqliteAlertReader::new(p.db.clone())),
        destinations: p.destinations.clone(),
        daily: inputs.daily,
    };
    let alert_sink = Arc::new(LateAlertSink::default());
    let engine = Arc::new(AlertEngine::new(AlertEngineDeps {
        servers: p.servers.clone(),
        plans: p.plans.clone(),
        alerts,
        sink: alert_sink.clone(),
        clock: inputs.clock.clone(),
        storage: Some(arka_application::ops::alerts::engine::AlertStorage {
            destinations: p.destinations.clone(),
            versions: p.versions.clone(),
        }),
    }));
    OpsRuntime {
        notifier: notifier.clone(),
        ctx,
        verification,
        center,
        alerts: engine,
        alert_sink,
        targets,
        rotation: Arc::new(Notify::new()),
        dispatcher,
    }
}

impl OpsRuntime {
    /// Binds the command bus and starts the background tasks: the notifications from the
    /// domain events (subscribe `events` before the relay publishes) and the verification.
    pub fn start(
        &self,
        bus: Arc<CommandBus>,
        mut events: broadcast::Receiver<EventEnvelope>,
        cancel: &CancellationToken,
    ) -> Vec<JoinHandle<()>> {
        if self.dispatcher.0.set(bus.clone()).is_err() {
            tracing::warn!("the operations context was already started");
        }
        let _ = self.alert_sink.0.set(bus);
        let center = self.center.clone();
        let engine = self.alerts.clone();
        let stop = cancel.clone();
        let notifications = tokio::spawn(async move {
            engine.start().await;
            let mut ticker = tokio::time::interval(NOTIFICATION_TICK);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => break,
                    _ = ticker.tick() => {
                        engine.tick().await;
                        center.tick().await;
                    }
                    received = events.recv() => match received {
                        Ok(envelope) => {
                            // The alerts first: what opens or repeats is what is notified.
                            engine.on_event(&envelope.event).await;
                            center.on_event(&envelope.event).await;
                        }
                        Err(broadcast::error::RecvError::Lagged(missed)) => {
                            tracing::warn!(missed, "notifications lagged behind the events");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                }
            }
        });
        vec![
            notifications,
            self.verification.clone().spawn(cancel.clone()),
        ]
    }

    /// The settings changed: the verification follows its schedule and the run logs their
    /// days.
    pub fn settings_changed(&self, settings: &Settings) {
        self.verification.set_schedule(settings.verification);
        self.rotation.notify_one();
    }

    /// "Verificar todo ahora".
    pub fn start_verification(&self) -> bool {
        self.verification.start()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use arka_domain::shared::RunId;

    use super::*;

    #[test]
    fn targets_are_remembered_until_clicked() {
        let targets = NotificationTargets::default();
        let run = RunId::new();
        let a = targets.remember(Some(NotificationTarget::Run(run)));
        let b = targets.remember(None);
        assert_ne!(a, b);
        assert_eq!(targets.take(b), None);
        assert_eq!(targets.take(a), Some(NotificationTarget::Run(run)));
        assert_eq!(targets.take(a), None, "only once");
        for _ in 0..300 {
            targets.remember(Some(NotificationTarget::Settings));
        }
        assert_eq!(
            targets.shown.lock().unwrap().len(),
            NotificationTargets::KEEP
        );
    }
}
