//! `NotificationCenter`: turns the alerts of the notification centre that open or repeat
//! (SDD §10.10) — and the correct runs, if the user wants them — into system notifications
//! and webhook calls, following the preferences of the user and the [`NotificationThrottle`].
//! The centre records every alert anyway: the preferences only decide what is shown outside.

use std::sync::{Arc, Mutex};

use arka_domain::DomainEvent;
use arka_domain::ops::{AlertEvent, AlertKind, AlertParams, Severity};
use arka_domain::shared::{ByteSize, PlanId, ServerId};
use secrecy::SecretString;

use super::throttle::NotificationThrottle;
use crate::format;
use crate::ops::lock;
use crate::ops::ports::{
    Notification, NotificationKind, NotificationLevel, NotificationTarget, Notifier, WebhookClient,
    WebhookMessage,
};
use crate::ports::{
    Clock, PlanRepository, SecretStore, ServerRepository, SettingsRepository, SystemInfo,
};

/// The ports the center needs.
#[derive(Clone)]
pub struct NotificationDeps {
    pub settings: Arc<dyn SettingsRepository>,
    pub servers: Arc<dyn ServerRepository>,
    pub plans: Arc<dyn PlanRepository>,
    pub secrets: Arc<dyn SecretStore>,
    pub notifier: Arc<dyn Notifier>,
    pub webhook: Arc<dyn WebhookClient>,
    pub system: Arc<dyn SystemInfo>,
    pub clock: Arc<dyn Clock>,
}

/// See the module docs. Cheap to share (`Arc`); the throttle state lives inside.
pub struct NotificationCenter {
    deps: NotificationDeps,
    throttle: Mutex<NotificationThrottle>,
    /// E-mail as one more channel (SDD §10.14), with its own preferences.
    email: Option<Arc<dyn crate::daily::email::EmailChannel>>,
}

impl NotificationCenter {
    #[must_use]
    pub fn new(deps: NotificationDeps) -> Self {
        Self::with_throttle(deps, NotificationThrottle::default())
    }

    #[must_use]
    pub fn with_throttle(deps: NotificationDeps, throttle: NotificationThrottle) -> Self {
        Self {
            deps,
            throttle: Mutex::new(throttle),
            email: None,
        }
    }

    /// E-mail is one more channel of the alerts, with its preferences per kind and the same
    /// throttling (SDD §10.14).
    #[must_use]
    pub fn with_email(mut self, email: Arc<dyn crate::daily::email::EmailChannel>) -> Self {
        self.email = Some(email);
        self
    }

    async fn email_wants(&self, kind: NotificationKind) -> bool {
        match &self.email {
            Some(email) => email.wants(kind).await,
            None => false,
        }
    }

    /// A domain event: an alert that opens or repeats (SDD §10.10), or a correct run, is
    /// notified if it is one of the kinds the user wants.
    pub async fn on_event(&self, event: &DomainEvent) {
        if let Some(notification) = self.classify(event).await {
            self.offer(notification).await;
        }
    }

    /// Delivers the grouped notifications whose window ended (call it every few seconds).
    pub async fn tick(&self) {
        let now = self.deps.clock.now();
        let ready = lock(&self.throttle).flush(now);
        for notification in ready {
            self.deliver(&notification).await;
        }
    }

    async fn offer(&self, notification: Notification) {
        let prefs = match self.deps.settings.get().await {
            Ok(settings) => settings.notifications,
            Err(e) => {
                tracing::warn!(error = %e, "notification preferences unavailable");
                return;
            }
        };
        if !prefs.allows(notification.kind) && !self.email_wants(notification.kind).await {
            return;
        }
        let now = self.deps.clock.now();
        let ready = lock(&self.throttle).offer(notification, now);
        for notification in ready {
            self.deliver(&notification).await;
        }
    }

    async fn deliver(&self, notification: &Notification) {
        if self.email_wants(notification.kind).await
            && let Some(email) = &self.email
        {
            email.deliver(notification).await;
        }
        let allowed = match self.deps.settings.get().await {
            Ok(settings) => settings.notifications.allows(notification.kind),
            Err(_) => true,
        };
        if !allowed {
            return;
        }
        if let Err(e) = self.deps.notifier.notify(notification).await {
            tracing::warn!(kind = notification.kind.as_str(), error = %e, "notification not shown");
        }
        let Ok(settings) = self.deps.settings.get().await else {
            return;
        };
        let Some(reference) = settings.webhook else {
            return;
        };
        let url: SecretString = match self.deps.secrets.get(&reference).await {
            Ok(url) => url,
            Err(e) => {
                tracing::warn!(error = %e, "webhook URL unavailable");
                return;
            }
        };
        let message = WebhookMessage {
            host: self.deps.system.host_name(),
            notification: notification.clone(),
            test: false,
        };
        if let Err(e) = self.deps.webhook.post(&url, &message).await {
            tracing::warn!(kind = notification.kind.as_str(), error = %e, "webhook not delivered");
        }
    }

    async fn plan_name(&self, id: PlanId) -> String {
        match self.deps.plans.get(id).await {
            Ok(Some(plan)) => plan.name().as_str().to_owned(),
            _ => "una tarea".to_owned(),
        }
    }

    async fn server_name(&self, id: ServerId) -> String {
        match self.deps.servers.get(id).await {
            Ok(Some(server)) => server.name().as_str().to_owned(),
            _ => "un servidor".to_owned(),
        }
    }

    /// The notification of an event, if it is one Arka notifies.
    async fn classify(&self, event: &DomainEvent) -> Option<Notification> {
        match event {
            DomainEvent::Alert(
                AlertEvent::AlertRaised {
                    alert_id,
                    kind,
                    severity,
                    params,
                    occurred_at,
                    ..
                }
                | AlertEvent::AlertRepeated {
                    alert_id,
                    kind,
                    severity,
                    params,
                    occurred_at,
                    ..
                },
            ) => {
                let (kind, level, title, body) = alert_texts(*kind, *severity, params)?;
                Some(Notification {
                    kind,
                    level,
                    title,
                    body,
                    target: Some(NotificationTarget::Alert(*alert_id)),
                    count: 1,
                    occurred_at: *occurred_at,
                })
            }
            DomainEvent::RunSucceeded {
                run_id,
                plan_id,
                server_id,
                occurred_at,
                ..
            } => Some(Notification {
                kind: NotificationKind::RunSucceeded,
                level: NotificationLevel::Info,
                title: format!("Copia correcta: {}", self.plan_name(*plan_id).await),
                body: self.server_name(*server_id).await,
                target: Some(NotificationTarget::Run(*run_id)),
                count: 1,
                occurred_at: *occurred_at,
            }),
            _ => None,
        }
    }
}

fn param<'a>(params: &'a AlertParams, key: &str, fallback: &'a str) -> &'a str {
    params
        .get(key)
        .map(String::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback)
}

fn bytes_param(params: &AlertParams, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(|v| v.parse::<u64>().ok())
        .map(|b| format::bytes(ByteSize::new(b)))
}

/// The texts of an alert in the system notification, and the preference that governs it.
/// Kinds without a preference (a server down, containers, quotas, destinations) stay in the
/// centre only.
fn alert_texts(
    kind: AlertKind,
    severity: Severity,
    params: &AlertParams,
) -> Option<(NotificationKind, NotificationLevel, String, String)> {
    let level = match severity {
        Severity::Critical => NotificationLevel::Error,
        Severity::Warning => NotificationLevel::Warn,
        Severity::Info => NotificationLevel::Info,
    };
    let plan = param(params, "planName", "una tarea");
    let server = param(params, "serverName", "un servidor");
    Some(match kind {
        AlertKind::RunFailed => (
            NotificationKind::RunFailed,
            level,
            format!("Copia fallida: {plan}"),
            format!("{server} · {}", param(params, "message", "")),
        ),
        AlertKind::HostKeyChanged => (
            NotificationKind::HostKeyChanged,
            level,
            format!("Ha cambiado la huella de {server}"),
            "Las copias de este servidor están bloqueadas hasta que confirmes la nueva huella \
             SSH o el certificado TLS."
                .to_owned(),
        ),
        AlertKind::RestoreFailed if params.contains_key("partial") => {
            let failed: u64 = param(params, "failed", "0").parse().unwrap_or(0);
            let ok: u64 = param(params, "succeeded", "0").parse().unwrap_or(0);
            (
                NotificationKind::RestoreFailed,
                level,
                "Restauración incompleta".to_owned(),
                format!(
                    "{failed} de {} elementos no se han podido restaurar.",
                    failed + ok
                ),
            )
        }
        AlertKind::RestoreFailed => (
            NotificationKind::RestoreFailed,
            level,
            "Restauración fallida".to_owned(),
            param(
                params,
                "message",
                "No se ha podido restaurar ningún elemento.",
            )
            .to_owned(),
        ),
        AlertKind::VersionDamaged if param(params, "state", "") == "missing" => (
            NotificationKind::VerificationFailed,
            level,
            format!("Versión desaparecida: {plan}"),
            "El fichero de la copia ya no está en el repositorio.".to_owned(),
        ),
        AlertKind::VersionDamaged => (
            NotificationKind::VerificationFailed,
            level,
            format!("Versión corrupta: {plan}"),
            "La copia guardada ya no coincide con su SHA-256. Haz una copia nueva cuanto \
             antes."
                .to_owned(),
        ),
        AlertKind::LowSpace => {
            let path = param(params, "path", "/");
            let free = bytes_param(params, "free").unwrap_or_else(|| "poco".to_owned());
            let title = if params.contains_key("serverId") {
                format!("Poco espacio en {server}")
            } else {
                "Poco espacio en el repositorio".to_owned()
            };
            let body = match (params.get("shortfallPlan"), bytes_param(params, "needed")) {
                (Some(plan), Some(needed)) => {
                    format!(
                        "La próxima copia de {plan} (~{needed}) no cabe: quedan {free} en {path}."
                    )
                }
                _ => format!("Quedan {free} libres en {path}."),
            };
            (NotificationKind::LowSpace, level, title, body)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use arka_domain::ops::AlertSubject;
    use arka_domain::shared::{AlertId, RunId, VersionId};
    use arka_time::SignedDuration;
    use futures::executor::block_on;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::ops::testing::OpsFakes;
    use crate::ports::Settings;
    use crate::testing::{TestEnv, mysql_access};

    fn center(env: &TestEnv, fakes: &OpsFakes) -> NotificationCenter {
        NotificationCenter::new(fakes.notification_deps(env))
    }

    fn raised(
        env: &TestEnv,
        kind: AlertKind,
        severity: Severity,
        pairs: &[(&str, &str)],
    ) -> (AlertId, DomainEvent) {
        let id = AlertId::new();
        let event = DomainEvent::Alert(AlertEvent::AlertRaised {
            alert_id: id,
            kind,
            severity,
            subject: AlertSubject::Server(arka_domain::shared::ServerId::new()),
            params: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            occurred_at: env.clock.now(),
        });
        (id, event)
    }

    fn run_failed(env: &TestEnv) -> (AlertId, DomainEvent) {
        raised(
            env,
            AlertKind::RunFailed,
            Severity::Critical,
            &[
                ("planName", "shop"),
                ("serverName", "web-01"),
                ("message", "Credenciales rechazadas"),
            ],
        )
    }

    #[test]
    fn an_opened_alert_is_notified_with_its_names_and_target() {
        let env = TestEnv::new();
        let fakes = OpsFakes::new();
        let c = center(&env, &fakes);
        let (id, event) = run_failed(&env);
        block_on(c.on_event(&event));
        let shown = fakes.notifier.shown();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].kind, NotificationKind::RunFailed);
        assert_eq!(shown[0].title, "Copia fallida: shop");
        assert_eq!(shown[0].body, "web-01 · Credenciales rechazadas");
        assert_eq!(shown[0].target, Some(NotificationTarget::Alert(id)));
        // No webhook configured: nothing posted.
        assert!(fakes.webhook.posted().is_empty());
    }

    #[test]
    fn raw_failures_are_not_notified_twice() {
        let env = TestEnv::new();
        let fakes = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let c = center(&env, &fakes);
        // The raw event: the alert engine turns it into an alert, which is what is notified.
        block_on(c.on_event(&DomainEvent::RunFailed {
            run_id: RunId::new(),
            plan_id: plan.id(),
            server_id: server.id(),
            error: arka_domain::execution::RunError::permanent(
                arka_domain::execution::ErrorCode::new("AuthFailed").unwrap(),
                "x",
            ),
            occurred_at: env.clock.now(),
        }));
        assert!(fakes.notifier.shown().is_empty());
    }

    #[test]
    fn kinds_follow_the_preferences_and_some_stay_in_the_centre() {
        let env = TestEnv::new();
        let fakes = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let c = center(&env, &fakes);
        let succeeded = DomainEvent::RunSucceeded {
            run_id: RunId::new(),
            plan_id: plan.id(),
            server_id: server.id(),
            version_id: VersionId::new(),
            occurred_at: env.clock.now(),
        };
        block_on(c.on_event(&succeeded));
        assert!(
            fakes.notifier.shown().is_empty(),
            "successes are off by default"
        );
        env.settings.update(|s: &mut Settings| {
            s.notifications.run_succeeded = true;
            s.notifications.run_failed = false;
        });
        block_on(c.on_event(&succeeded));
        block_on(c.on_event(&run_failed(&env).1));
        // A server down has no system preference: only the centre.
        block_on(
            c.on_event(
                &raised(
                    &env,
                    AlertKind::ServerDown,
                    Severity::Critical,
                    &[("serverName", "web-01")],
                )
                .1,
            ),
        );
        let shown = fakes.notifier.shown();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].kind, NotificationKind::RunSucceeded);
    }

    #[test]
    fn host_keys_versions_restores_and_low_space() {
        let env = TestEnv::new();
        let fakes = OpsFakes::new();
        let c = center(&env, &fakes);
        for (kind, severity, pairs) in [
            (
                AlertKind::HostKeyChanged,
                Severity::Critical,
                vec![("serverName", "web-01")],
            ),
            (
                AlertKind::VersionDamaged,
                Severity::Critical,
                vec![("planName", "shop"), ("state", "corrupt")],
            ),
            (
                AlertKind::RestoreFailed,
                Severity::Warning,
                vec![("partial", "true"), ("succeeded", "1"), ("failed", "1")],
            ),
            (
                AlertKind::LowSpace,
                Severity::Warning,
                vec![("path", "/Volumes/Backup"), ("free", "1000000000")],
            ),
        ] {
            block_on(c.on_event(&raised(&env, kind, severity, &pairs).1));
        }
        let shown = fakes.notifier.shown();
        let kinds: Vec<_> = shown.iter().map(|n| n.kind).collect();
        assert_eq!(
            kinds,
            vec![
                NotificationKind::HostKeyChanged,
                NotificationKind::VerificationFailed,
                NotificationKind::RestoreFailed,
                NotificationKind::LowSpace
            ]
        );
        assert_eq!(shown[0].title, "Ha cambiado la huella de web-01");
        assert_eq!(shown[1].title, "Versión corrupta: shop");
        assert_eq!(
            shown[2].body,
            "1 de 2 elementos no se han podido restaurar."
        );
        assert_eq!(shown[3].title, "Poco espacio en el repositorio");
        assert!(
            shown[3].body.contains("/Volumes/Backup"),
            "{}",
            shown[3].body
        );
    }

    #[test]
    fn bursts_are_grouped_and_the_webhook_gets_them_too() {
        let env = TestEnv::new();
        let fakes = OpsFakes::new();
        fakes.configure_webhook(&env, "https://hooks.example.com/T0K3N");
        let c = center(&env, &fakes);
        for _ in 0..5 {
            block_on(c.on_event(&run_failed(&env).1));
        }
        assert_eq!(fakes.notifier.shown().len(), 1, "the rest are held");
        block_on(c.tick());
        assert_eq!(fakes.notifier.shown().len(), 1, "the window is still open");
        env.clock.advance(SignedDuration::from_mins(3));
        block_on(c.tick());
        let shown = fakes.notifier.shown();
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[1].count, 4);
        assert_eq!(shown[1].title, "4 copias más han fallado");
        let posted = fakes.webhook.posted();
        assert_eq!(
            posted.len(),
            2,
            "the webhook receives the same notifications"
        );
        assert_eq!(posted[0].0, "https://hooks.example.com/T0K3N");
        assert_eq!(posted[1].1.notification.count, 4);
        assert_eq!(posted[1].1.host, "Mac mini de prueba");
    }
}
