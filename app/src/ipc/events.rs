//! Typed events for the bindings (`events.runProgress.listen(…)`), with the names of the
//! contract. The payloads are the application DTOs; these newtypes only give them a name.

use arka_application::dto::{
    ReadModelInvalidatedEvent, RepositoryStatusEvent, RestoreProgressDto, RestoreStateEvent,
    RunProgressDto, RunStateEvent, ServerHealthEvent,
};
use serde::{Deserialize, Serialize};

use crate::events::{
    READMODEL_INVALIDATED, REPOSITORY_STATUS, RESTORE_PROGRESS, RESTORE_STATE, RUN_PROGRESS,
    RUN_STATE, SERVER_HEALTH,
};

/// `run://progress`: every active run, ≤ 10 Hz.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct RunProgressPayload(pub Vec<RunProgressDto>);

impl tauri_specta::Event for RunProgressPayload {
    const NAME: &'static str = RUN_PROGRESS;
}

/// `run://state`: every run transition.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct RunStatePayload(pub RunStateEvent);

impl tauri_specta::Event for RunStatePayload {
    const NAME: &'static str = RUN_STATE;
}

/// `server://health`: after every probe.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ServerHealthPayload(pub ServerHealthEvent);

impl tauri_specta::Event for ServerHealthPayload {
    const NAME: &'static str = SERVER_HEALTH;
}

/// `repository://status`: every 60 s and when it changes.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct RepositoryStatusPayload(pub RepositoryStatusEvent);

impl tauri_specta::Event for RepositoryStatusPayload {
    const NAME: &'static str = REPOSITORY_STATUS;
}

/// `readmodel://invalidated`: query keys to refetch after a projection.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ReadModelInvalidatedPayload(pub ReadModelInvalidatedEvent);

impl tauri_specta::Event for ReadModelInvalidatedPayload {
    const NAME: &'static str = READMODEL_INVALIDATED;
}

/// `restore://progress`: every item of the restores in progress, ≤ 10 Hz.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct RestoreProgressPayload(pub Vec<RestoreProgressDto>);

impl tauri_specta::Event for RestoreProgressPayload {
    const NAME: &'static str = RESTORE_PROGRESS;
}

/// `restore://state`: every transition of a restore job or of one of its items.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct RestoreStatePayload(pub RestoreStateEvent);

impl tauri_specta::Event for RestoreStatePayload {
    const NAME: &'static str = RESTORE_STATE;
}

/// `app://notification`: a system notification was shown (RF-21); the UI toasts it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct AppNotificationPayload(pub arka_application::ops::dto::AppNotificationDto);

impl tauri_specta::Event for AppNotificationPayload {
    const NAME: &'static str = crate::events::APP_NOTIFICATION;
}

/// `app://navigate`: the user clicked a system notification; open its detail.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct AppNavigatePayload(pub arka_application::ops::dto::AppNavigateDto);

impl tauri_specta::Event for AppNavigatePayload {
    const NAME: &'static str = crate::events::APP_NAVIGATE;
}

/// `update://status`: the update of Arka changed state or its download advanced.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct UpdateStatusPayload(pub crate::updates::UpdateStatusDto);

impl tauri_specta::Event for UpdateStatusPayload {
    const NAME: &'static str = crate::events::UPDATE_STATUS;
}
