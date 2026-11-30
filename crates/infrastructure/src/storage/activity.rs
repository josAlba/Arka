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
        S::DestinationQuotaChanged { name, to, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.quotaChanged",
            json!({
                "destination": name.as_str(),
                "max": to.map(|q| q.max().bytes()),
                "policy": to.map(|q| q.when_full().as_str()),
            }),
            match to {
                Some(q) => format!("Espacio máximo de {name}: {}", format::bytes(q.max())),
                None => format!("{name} ya no tiene espacio máximo"),
            },
        ),
        S::DestinationQuotaExceeded {
            name, used, max, ..
        } => entry(
            ActivityCategory::System,
            ActivityLevel::Warn,
            "activity.destination.quotaExceeded",
            json!({ "destination": name.as_str(), "used": used.bytes(), "max": max.bytes() }),
            format!(
                "{name} ha llegado a su espacio máximo: {} de {}",
                format::bytes(*used),
                format::bytes(*max)
            ),
        ),
        S::DestinationQuotaRestored {
            name, used, max, ..
        } => entry(
            ActivityCategory::System,
            ActivityLevel::Info,
            "activity.destination.quotaRestored",
            json!({ "destination": name.as_str(), "used": used.bytes(), "max": max.bytes() }),
            format!(
                "{name} vuelve a estar por debajo de su espacio máximo ({} de {})",
                format::bytes(*used),
                format::bytes(*max)
            ),
        ),
        S::DestinationTransferStarted {
            from_name,
            to_name,
            mode,
            ..
        } => entry(
            ActivityCategory::System,
            ActivityLevel::Info,
            "activity.transfer.started",
            json!({ "from": from_name.as_str(), "to": to_name.as_str(), "mode": mode.as_str() }),
            format!(
                "{} de {from_name} a {to_name} iniciada",
                transfer_word(*mode)
            ),
        ),
        S::DestinationTransferCompleted {
            from_name,
            to_name,
            mode,
            copied,
            skipped,
            failed,
            bytes,
            ..
        } => entry(
            ActivityCategory::System,
            if *failed > 0 {
                ActivityLevel::Warn
            } else {
                ActivityLevel::Info
            },
            "activity.transfer.completed",
            json!({
                "from": from_name.as_str(), "to": to_name.as_str(), "mode": mode.as_str(),
                "copied": copied, "skipped": skipped, "failed": failed, "bytes": bytes.bytes(),
            }),
            format!(
                "{} de {from_name} a {to_name} terminada: {copied} copiadas, {skipped} saltadas, {failed} con error ({})",
                transfer_word(*mode),
                format::bytes(*bytes)
            ),
        ),
        S::DestinationTransferFailed {
            from_name,
            to_name,
            reason,
            resumable,
            ..
        } => entry(
            ActivityCategory::System,
            ActivityLevel::Error,
            "activity.transfer.failed",
            json!({ "from": from_name.as_str(), "to": to_name.as_str(), "message": reason, "resumable": resumable }),
            format!("Transferencia de {from_name} a {to_name} detenida: {reason}"),
        ),
        S::DestinationTransferCancelled {
            from_name, to_name, ..
        } => entry(
            ActivityCategory::System,
            ActivityLevel::Info,
            "activity.transfer.cancelled",
            json!({ "from": from_name.as_str(), "to": to_name.as_str() }),
            format!("Transferencia de {from_name} a {to_name} cancelada"),
        ),
        S::DestinationEncryptionEnabled { name, key, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.encryptionEnabled",
            json!({ "destination": name.as_str(), "key": key.as_str() }),
            format!("Cifrado activado en {name}"),
        ),
        S::DestinationEncryptionDisabled { name, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Warn,
            "activity.destination.encryptionDisabled",
            json!({ "destination": name.as_str() }),
            format!("Cifrado desactivado en {name}: las próximas copias irán sin cifrar"),
        ),
        S::DestinationPasswordChanged {
            name,
            with_recovery_key,
            ..
        } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.passwordChanged",
            json!({ "destination": name.as_str(), "recoveryKey": with_recovery_key }),
            if *with_recovery_key {
                format!("Contraseña de cifrado cambiada en {name} con la clave de recuperación")
            } else {
                format!("Contraseña de cifrado cambiada en {name}")
            },
        ),
        S::DestinationKeyRotated { name, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.keyRotated",
            json!({ "destination": name.as_str() }),
            format!("Clave de cifrado rotada en {name}"),
        ),
        // A measure is statistics, not activity.
        S::DestinationSpeedMeasured { .. } => return None,
        S::DestinationBandwidthChanged { name, to, .. } => entry(
            ActivityCategory::Config,
            ActivityLevel::Info,
            "activity.destination.bandwidthChanged",
            json!({ "destination": name.as_str(), "limited": to.is_some() }),
            if to.is_some() {
                format!("Límite de velocidad de {name} cambiado")
            } else {
                format!("Límite de velocidad de {name} quitado")
            },
        ),
        S::DedupRepositoryInitialized { name, .. } => entry(
            ActivityCategory::System,
            ActivityLevel::Info,
            "activity.dedup.initialized",
            json!({ "destination": name.as_str() }),
            format!("Repositorio de copias incrementales creado en {name}"),
        ),
        S::DedupRepositoryPruned {
            name,
            packs_deleted,
            packs_repacked,
            bytes_freed,
            ..
        } => entry(
            ActivityCategory::System,
            ActivityLevel::Info,
            "activity.dedup.pruned",
            json!({
                "destination": name.as_str(),
                "freed": bytes_freed.bytes(),
                "deleted": packs_deleted,
                "repacked": packs_repacked,
            }),
            format!(
                "Compactado {name}: liberados {} · {packs_deleted} paquetes borrados · \
                 {packs_repacked} rehechos",
                format::bytes(*bytes_freed)
            ),
        ),
        S::DedupRepositoryDamaged { name, packs, .. } => entry(
            ActivityCategory::System,
            ActivityLevel::Error,
            "activity.dedup.damaged",
            json!({ "destination": name.as_str(), "packs": packs.len() }),
            format!(
                "Repositorio de copias incrementales dañado en {name}: {} paquetes ausentes o \
                 distintos",
                packs.len()
            ),
        ),
        S::VersionCopyDeleted { reason, .. } => match reason {
            DeletionReason::Retention {
                rule: arka_domain::catalog::RetentionRule::DestinationQuota,
            } => entry(
                ActivityCategory::Retention,
                ActivityLevel::Info,
                "activity.copy.deletedByQuota",
                json!({ "destination": destination, "plan": plan }),
                format!("Copia de {plan} liberada de {destination} por su espacio máximo"),
            ),
            DeletionReason::Retention { .. } => entry(
                ActivityCategory::Retention,
                ActivityLevel::Info,
                "activity.copy.deletedByRetention",
                json!({ "destination": destination, "plan": plan }),
                format!("Copia de {plan} eliminada de {destination} por la retención"),
            ),
            // The deletion of the version itself already has its entry; a transfer has one
            // summary, not a line per version.
            _ => return None,
        },
    })
}

const fn transfer_word(mode: arka_domain::storage::TransferMode) -> &'static str {
    match mode {
        arka_domain::storage::TransferMode::Move => "Transferencia (mover)",
        arka_domain::storage::TransferMode::Copy => "Transferencia (copiar)",
    }
}
