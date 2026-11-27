//! `ApplyAlertSignals` (internal: only the `AlertEngine` dispatches it, no IPC). An `Open`
//! of an alert that is already open is a repetition (one more time, unread again); a
//! `Resolve` closes the open alert of that kind and subject, if any.

use std::sync::Arc;

use arka_domain::ops::{Alert, AlertSignal, ResolvedBy};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::alerts::ports::AlertRepository;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyAlertSignals {
    pub signals: Vec<AlertSignal>,
}

impl Command for ApplyAlertSignals {
    type Output = ();
    const NAME: &'static str = "ApplyAlertSignals";
}

pub struct ApplyAlertSignalsHandler {
    alerts: Arc<dyn AlertRepository>,
}

impl ApplyAlertSignalsHandler {
    #[must_use]
    pub fn new(_ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            alerts: ops.alerts.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ApplyAlertSignals> for ApplyAlertSignalsHandler {
    async fn handle(&self, cmd: ApplyAlertSignals) -> Result<(), AppError> {
        for signal in cmd.signals {
            match signal {
                AlertSignal::Open {
                    kind,
                    severity,
                    subject,
                    params,
                    at,
                } => {
                    let mut alert = match self.alerts.find_open(kind, &subject).await? {
                        Some(mut open) => {
                            open.repeat(severity, params, at)?;
                            open
                        }
                        None => Alert::raise(kind, severity, subject, params, at),
                    };
                    self.alerts.save(&mut alert).await?;
                }
                AlertSignal::Resolve { kind, subject, at } => {
                    if let Some(mut open) = self.alerts.find_open(kind, &subject).await? {
                        open.resolve(ResolvedBy::Auto, at)?;
                        self.alerts.save(&mut open).await?;
                    }
                }
                AlertSignal::ResolveServer { server, at } => {
                    for mut open in self.alerts.list_open().await? {
                        if open.subject().server() == Some(server) {
                            open.resolve(ResolvedBy::Auto, at)?;
                            self.alerts.save(&mut open).await?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
