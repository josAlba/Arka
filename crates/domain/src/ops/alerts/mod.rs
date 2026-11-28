//! The notification centre (SDD §10.10): what needs attention, grouped and resolved by
//! itself when the problem goes away.

mod alert;
mod events;
mod policy;
mod values;

#[cfg(test)]
mod policy_tests;

pub use alert::{Alert, AlertParts};
pub use events::AlertEvent;
pub use policy::{AlertPolicy, AlertSignal, EventFacts, HOST_KEY_MISMATCH};
pub use values::{AlertKind, AlertParams, AlertState, AlertSubject, ResolvedBy, Severity};
