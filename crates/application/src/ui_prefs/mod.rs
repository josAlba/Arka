//! Interface preferences (SDD §14.3 "Disposición personal", RF-62): small JSON documents the
//! UI keeps in the app database instead of the browser storage, so they survive restarts and
//! a cleared web view cache. The first one is the personal layout of the schematic, one per
//! layout mode (`schematic.layout.convergent`, `schematic.layout.radial`).
//!
//! Arka does not interpret them: the UI owns their shape (and validates what it reads back).
//! The application only checks the key, the size and that the value is a JSON object; the
//! store checks the JSON itself.

pub mod commands;
pub mod ports;
pub mod queries;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use arka_domain::DomainError;

use self::commands::{SetUiPreferences, SetUiPreferencesHandler};
use self::ports::UiPreferencesStore;
use self::queries::{GetUiPreferences, GetUiPreferencesHandler};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::context::AppContext;

/// The longest key.
pub const MAX_KEY_LEN: usize = 64;
/// The largest value (a layout with a few hundred nodes is ~30 KB).
pub const MAX_VALUE_BYTES: usize = 256 * 1024;

/// What the interface preferences need, besides the [`AppContext`] (its clock).
#[derive(Clone)]
pub struct UiPrefsContext {
    pub store: Arc<dyn UiPreferencesStore>,
}

/// Registers `SetUiPreferences`.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    prefs: &UiPrefsContext,
) -> CommandBusBuilder {
    builder.handler::<SetUiPreferences>(Arc::new(SetUiPreferencesHandler::new(ctx, prefs)))
}

/// Registers `GetUiPreferences`.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, prefs: &UiPrefsContext) -> QueryBusBuilder {
    builder.handler::<GetUiPreferences>(Arc::new(GetUiPreferencesHandler::new(prefs)))
}

/// A key: 1 to [`MAX_KEY_LEN`] characters among `a-z`, `0-9`, `.`, `-` and `_`.
pub(crate) fn validate_key(key: &str) -> Result<(), DomainError> {
    let valid = !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
        });
    if valid {
        Ok(())
    } else {
        Err(DomainError::InvalidValue {
            field: "key",
            reason: format!("1 to {MAX_KEY_LEN} characters among a-z, 0-9, '.', '-' and '_'"),
        })
    }
}

/// A value: a JSON object of [`MAX_VALUE_BYTES`] at most (the store checks the JSON itself).
pub(crate) fn validate_value(value: &str) -> Result<(), DomainError> {
    if value.len() > MAX_VALUE_BYTES {
        return Err(DomainError::InvalidValue {
            field: "value",
            reason: format!("{} bytes at most", MAX_VALUE_BYTES),
        });
    }
    let trimmed = value.trim();
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
        return Err(DomainError::InvalidValue {
            field: "value",
            reason: "must be a JSON object".to_owned(),
        });
    }
    Ok(())
}
