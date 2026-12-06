//! E-mail (SDD §10.14): the SMTP connection from the settings and the keychain, the alerts
//! as one more channel of the [`NotificationCenter`](crate::ops::notifications::NotificationCenter),
//! the test message and the report.

use std::sync::Arc;

use async_trait::async_trait;

use super::ports::{DailyStore, EmailError, EmailMessage, EmailSender, EmailServer, SmtpConfig};
use crate::ops::ports::{Notification, NotificationKind, NotificationTarget};
use crate::ports::{SecretStore, SystemInfo};

/// One more channel of the notification centre.
#[async_trait]
pub trait EmailChannel: Send + Sync {
    /// The user wants this kind by e-mail (and e-mail is configured).
    async fn wants(&self, kind: NotificationKind) -> bool;
    /// Sends it (errors only go to the log: the centre has the alert anyway).
    async fn deliver(&self, notification: &Notification);
}

/// The `arka://` link of a notification target (opens the detail in the app).
#[must_use]
pub fn arka_link(target: Option<&NotificationTarget>) -> String {
    match target {
        Some(target) => {
            let (kind, id) = target.parts();
            id.map_or_else(
                || format!("arka://{kind}"),
                |id| format!("arka://{kind}/{id}"),
            )
        }
        None => "arka://alerts".to_owned(),
    }
}

/// The connection of `server` with its password from the keychain.
pub async fn smtp_config(
    server: &EmailServer,
    secrets: &dyn SecretStore,
    helo: String,
) -> Result<SmtpConfig, EmailError> {
    let password = match &server.password {
        Some(reference) => Some(
            secrets
                .get(reference)
                .await
                .map_err(|e| EmailError::Invalid(format!("password not available: {e}")))?,
        ),
        None => None,
    };
    Ok(SmtpConfig {
        host: server.host.clone(),
        port: server.port,
        security: server.security,
        user: server.user.clone(),
        password,
        from: server.from.clone(),
        helo,
    })
}

/// The name of this computer as an `EHLO` argument (letters, digits, `-` and `.`).
#[must_use]
pub fn helo_name(host: &str) -> String {
    let name: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_matches('-').to_ascii_lowercase();
    if name.is_empty() {
        "arka.local".to_owned()
    } else {
        name
    }
}

/// The e-mail of an alert.
#[must_use]
pub fn alert_message(host: &str, to: &[String], notification: &Notification) -> EmailMessage {
    let more = if notification.count > 1 {
        format!(" ({} veces)", notification.count)
    } else {
        String::new()
    };
    let link = arka_link(notification.target.as_ref());
    EmailMessage {
        to: to.to_vec(),
        subject: format!("Arka · {}{more}", notification.title),
        text: format!(
            "{}\n\n{}\n\nEquipo: {host}\nAbrir en Arka: {link}\n\n— Arka (no incluye contraseñas ni contenido de ficheros)\n",
            notification.title, notification.body
        ),
        html: None,
    }
}

/// The test message of Ajustes.
#[must_use]
pub fn test_message(host: &str, to: &[String]) -> EmailMessage {
    EmailMessage {
        to: to.to_vec(),
        subject: "Arka · email de prueba".to_owned(),
        text: format!(
            "Este es el email de prueba de Arka en {host}.\n\nSi lo recibes, los avisos y el informe llegarán a esta dirección.\n\nAbrir Arka: arka://settings\n"
        ),
        html: None,
    }
}

/// The alerts by e-mail.
pub struct EmailAlerts {
    store: Arc<dyn DailyStore>,
    sender: Arc<dyn EmailSender>,
    secrets: Arc<dyn SecretStore>,
    system: Arc<dyn SystemInfo>,
}

impl EmailAlerts {
    #[must_use]
    pub fn new(
        store: Arc<dyn DailyStore>,
        sender: Arc<dyn EmailSender>,
        secrets: Arc<dyn SecretStore>,
        system: Arc<dyn SystemInfo>,
    ) -> Self {
        Self {
            store,
            sender,
            secrets,
            system,
        }
    }
}

#[async_trait]
impl EmailChannel for EmailAlerts {
    async fn wants(&self, kind: NotificationKind) -> bool {
        match self.store.settings().await {
            Ok(settings) => {
                settings.email.as_ref().is_some_and(|e| !e.to.is_empty())
                    && settings.email_alerts.allows(kind)
            }
            Err(_) => false,
        }
    }

    async fn deliver(&self, notification: &Notification) {
        let Ok(settings) = self.store.settings().await else {
            return;
        };
        let Some(server) = settings.email else {
            return;
        };
        let host = self.system.host_name();
        let config = match smtp_config(&server, &*self.secrets, helo_name(&host)).await {
            Ok(config) => config,
            Err(e) => {
                tracing::warn!(error = %e, "alert e-mail not sent");
                return;
            }
        };
        let message = alert_message(&host, &server.to, notification);
        if let Err(e) = self.sender.send(&config, &message).await {
            tracing::warn!(kind = notification.kind.as_str(), error = %e, "alert e-mail not sent");
        }
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::shared::AlertId;
    use arka_time::Timestamp;

    use super::*;
    use crate::ops::ports::NotificationLevel;

    #[test]
    fn messages_carry_links_not_secrets() {
        let id = AlertId::new();
        let n = Notification {
            kind: NotificationKind::RunFailed,
            level: NotificationLevel::Error,
            title: "Copia fallida: shop".into(),
            body: "web-01 · timeout".into(),
            target: Some(NotificationTarget::Alert(id)),
            count: 3,
            occurred_at: Timestamp::now(),
        };
        let m = alert_message("Mac mini", &["ana@example.com".into()], &n);
        assert_eq!(m.subject, "Arka · Copia fallida: shop (3 veces)");
        assert!(m.text.contains(&format!("arka://alert/{id}")));
        assert_eq!(arka_link(None), "arka://alerts");
        assert_eq!(
            arka_link(Some(&NotificationTarget::Settings)),
            "arka://settings"
        );
        assert_eq!(helo_name("Mac mini de Ana"), "mac-mini-de-ana");
        assert_eq!(helo_name("···"), "arka.local");
        assert!(test_message("Mac", &[]).subject.contains("prueba"));
    }
}
