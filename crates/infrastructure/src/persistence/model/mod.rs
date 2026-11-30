//! Persistence DTOs (private to the infrastructure): serde mirrors of the domain value
//! objects stored in the `*_json` columns, mapped to and from the domain. The domain knows
//! no serde; rehydration goes through the domain constructors (`restore`, `new`), so a value
//! that no longer validates surfaces as a `RepoError::Backend("corrupt data …")`.

pub(crate) mod appearance;
pub(crate) mod dedup;
pub(crate) mod enums;
pub(crate) mod events;
pub(crate) mod execution;
pub(crate) mod inventory;
pub(crate) mod restore;
pub(crate) mod tasks;
