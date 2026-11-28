#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use futures::executor::block_on;

use super::commands::SetUiPreferences;
use super::ports::MemoryUiPreferencesStore;
use super::queries::GetUiPreferences;
use super::{MAX_VALUE_BYTES, UiPrefsContext, register_commands, register_queries};
use crate::bus::{CommandBus, QueryBus};
use crate::testing::TestEnv;

const KEY: &str = "schematic.layout.convergent";

struct Fixture {
    env: TestEnv,
    store: Arc<MemoryUiPreferencesStore>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            env: TestEnv::new(),
            store: Arc::default(),
        }
    }

    fn ctx(&self) -> UiPrefsContext {
        UiPrefsContext {
            store: self.store.clone(),
        }
    }

    fn commands(&self) -> CommandBus {
        register_commands(
            CommandBus::builder_without_transactions(),
            &self.env.ctx,
            &self.ctx(),
        )
        .build()
    }

    fn queries(&self) -> QueryBus {
        register_queries(QueryBus::builder(), &self.ctx()).build()
    }

    fn get(&self, key: &str) -> Option<String> {
        block_on(self.queries().ask(GetUiPreferences { key: key.into() })).unwrap()
    }
}

#[test]
fn stores_reads_and_forgets_a_preference() {
    let f = Fixture::new();
    assert_eq!(f.get(KEY), None, "never saved");
    let value = r#"{"version":1,"nodes":{"mac":{"x":10,"y":20}}}"#;
    block_on(f.commands().dispatch(SetUiPreferences {
        key: KEY.into(),
        value: Some(value.into()),
    }))
    .unwrap();
    assert_eq!(f.get(KEY).as_deref(), Some(value));
    // Each layout mode is its own preference.
    assert_eq!(f.get("schematic.layout.radial"), None);

    block_on(f.commands().dispatch(SetUiPreferences {
        key: KEY.into(),
        value: None,
    }))
    .unwrap();
    assert_eq!(f.get(KEY), None);
}

#[test]
fn rejects_bad_keys_and_values() {
    let f = Fixture::new();
    let bus = f.commands();
    let too_long = "a".repeat(65);
    for key in ["", "Schematic", "a b", "../x", too_long.as_str()] {
        let err = block_on(bus.dispatch(SetUiPreferences {
            key: key.into(),
            value: Some("{}".into()),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation", "{key:?}");
        let err = block_on(f.queries().ask(GetUiPreferences { key: key.into() })).unwrap_err();
        assert_eq!(err.code(), "validation", "{key:?}");
    }
    let huge = format!("{{\"x\":\"{}\"}}", "a".repeat(MAX_VALUE_BYTES));
    for value in ["[1,2]", "42", "\"text\"", "", huge.as_str()] {
        let err = block_on(bus.dispatch(SetUiPreferences {
            key: KEY.into(),
            value: Some(value.into()),
        }))
        .unwrap_err();
        assert_eq!(
            err.code(),
            "validation",
            "{}",
            &value[..value.len().min(20)]
        );
    }
    assert_eq!(f.store.value(KEY), None, "nothing stored");
}
