//! The notification centre (SDD §10.10, RF-47): the `Alert` aggregate stored in `alerts`,
//! the [`engine::AlertEngine`] that drives the pure `AlertPolicy` and the read model
//! `rm_alerts`.

pub mod dto;
pub mod engine;
pub mod ports;

use arka_domain::ops::{AlertEvent, AlertSignal};
use async_trait::async_trait;

use crate::bus::CommandBus;
use crate::error::AppError;
use crate::ops::commands::{ApplyAlertSignals, ClearResolvedAlerts};

/// React-query keys to refetch after an alert event (`['alerts', …]`: the bell, its panel
/// and the view).
#[must_use]
pub fn invalidated_keys(_event: &AlertEvent) -> Vec<Vec<String>> {
    vec![vec!["alerts".to_owned()]]
}

/// The engine applies its signals through the command bus.
#[async_trait]
impl ports::AlertSignalSink for CommandBus {
    async fn apply(&self, signals: Vec<AlertSignal>) -> Result<(), AppError> {
        self.dispatch(ApplyAlertSignals { signals }).await
    }

    async fn purge(&self, older_than_days: u32) -> Result<(), AppError> {
        self.dispatch(ClearResolvedAlerts {
            older_than_days: Some(older_than_days),
        })
        .await
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests;
