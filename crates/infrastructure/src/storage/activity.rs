//! The activity entries of the destinations and their copies (SDD §8.2).

use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_application::format;
use arka_domain::catalog::DeletionReason;
use arka_domain::storage::StorageEvent;
use serde_json::{Value, json};

/// One entry of the activity log.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StorageEntry {
    pub category: ActivityCategory,
    pub level: ActivityLevel,
    pub key: &'static str,
    pub params: Value,
    pub message: String,
}

/// `destination`: the name of the destination of a copy event; `plan`: its plan.
pub(crate) fn describe(
    event: &StorageEvent,
    destination: &str,
    plan: Option<&str>,
) -> Option<StorageEntry> {
    use StorageEvent as S;
    let entry = |category, level, key, params, message| StorageEntry {
        category,
        level,
        key,
        params,
        message,
    };
    let plan = plan.unwrap_or_default();
    Some(match event {
        S::DestinationAdded { name, kind, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.added",
            json!({ "destination": name.as_str(), "kind": kind.as_str() }),
            format!("Destino añadido: {name}"),
        ),
        S::DestinationUpdated { name, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.updated",
            json!({ "destination": name.as_str() }),
            format!("Destino editado: {name}"),
        ),
        S::DestinationRemoved { name, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.removed",
            json!({ "destination": name.as_str() }),
            format!("Destino eliminado: {name}"),
        ),
        S::DestinationConnected { name, .. } => entry(
            ActivityCategory::System,
            ActivityLevel::Info,
            "activity.destination.connected",
            json!({ "destination": name.as_str() }),
            format!("{name} conectado"),
        ),
        S::DestinationDisconnected { name, .. } => entry(
            ActivityCategory::System,
            ActivityLevel::Info,
            "activity.destination.disconnected",
            json!({ "destination": name.as_str() }),
            format!("{name} desconectado"),
        ),
        S::DestinationError { name, message, .. } => entry(
            ActivityCategory::System,
            ActivityLevel::Error,
            "activity.destination.error",
            json!({ "destination": name.as_str(), "message": message }),
            format!("{name}: {message}"),
        ),
        S::VersionCopyStored { stored_size, .. } => entry(
            ActivityCategory::Run,
            ActivityLevel::Info,
            "activity.copy.stored",
            json!({ "destination": destination, "plan": plan, "size": stored_size.bytes() }),
            format!(
                "Copia de {plan} guardada en {destination} ({})",
                format::bytes(*stored_size)
            ),
        ),
        S::VersionCopyPending { .. } => entry(
            ActivityCategory::Run,
            ActivityLevel::Warn,
            "activity.copy.pending",
            json!({ "destination": destination, "plan": plan }),
            format!("Copia de {plan} pendiente: {destination} no está disponible"),
        ),
        S::VersionCopyFailed { message, .. } => entry(
            ActivityCategory::Run,
            ActivityLevel::Error,
            "activity.copy.failed",
            json!({ "destination": destination, "plan": plan, "message": message }),
            message.clone(),
        ),
        S::VersionCopyDeleted { reason, .. } => match reason {
            DeletionReason::Retention { .. } => entry(
                ActivityCategory::Retention,
                ActivityLevel::Info,
                "activity.copy.deletedByRetention",
                json!({ "destination": destination, "plan": plan }),
                format!("Copia de {plan} eliminada de {destination} por la retención"),
            ),
            // The deletion of the version itself already has its entry.
            _ => return None,
        },
    })
}
