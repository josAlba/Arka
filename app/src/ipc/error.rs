//! `IpcError { code, messageKey, details }` (SDD §15): what a failed command rejects with.

use arka_application::AppError;
use serde::Serialize;

/// The error of every IPC command. `code` is stable (`already_running`, `plan_disabled`,
/// `server_offline`, `not_found`, `validation`…), `messageKey` is the i18n key of the text
/// to show and `details` is technical (never contains secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: String,
    pub message_key: String,
    pub details: String,
}

impl IpcError {
    /// The backend is still starting (or failed to start).
    #[must_use]
    pub fn unavailable(details: impl Into<String>) -> Self {
        Self {
            code: "unavailable".to_owned(),
            message_key: "errors.unavailable".to_owned(),
            details: details.into(),
        }
    }

    /// A failure outside the buses (Finder, login item…).
    #[must_use]
    pub fn internal(details: impl Into<String>) -> Self {
        Self {
            code: "internal".to_owned(),
            message_key: "errors.internal".to_owned(),
            details: details.into(),
        }
    }
}

impl From<AppError> for IpcError {
    fn from(error: AppError) -> Self {
        Self {
            code: error.code().to_owned(),
            message_key: error.message_key().to_owned(),
            details: error.details(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use arka_application::ConflictKind;

    use super::*;

    #[test]
    fn maps_app_errors_to_the_contract() {
        let e = IpcError::from(AppError::Conflict(ConflictKind::AlreadyRunning));
        assert_eq!(e.code, "already_running");
        assert_eq!(e.message_key, "errors.conflict.alreadyRunning");
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({
                "code": "already_running",
                "messageKey": "errors.conflict.alreadyRunning",
                "details": "conflict: AlreadyRunning"
            })
        );
        assert_eq!(IpcError::unavailable("starting").code, "unavailable");
    }
}
