//! The macOS keychain without extra permission sheets.
//!
//! The `keyring` crate writes and deletes through `SecKeychainFindGenericPassword`, which
//! also **reads the secret** of the existing item before changing it. Every write of the
//! vault (a migrated secret, a remembered password) thus became a read (one sheet) plus a
//! modification (another sheet) for any app the item does not trust yet: after an update, or
//! after "Allow" instead of "Always Allow". These helpers use `SecItem*` with queries that
//! never ask for the data unless the data is what we want:
//! - [`read`]: `SecItemCopyMatching` with `kSecReturnData` (the only call that needs it);
//! - [`write`]: `SecItemAdd`, and `SecItemUpdate` when the item exists (no read);
//! - [`delete`]: `SecItemDelete` (no read);
//! - [`exists`]: attributes only (no read, never a sheet).
//!
//! They block (macOS may show its sheet): call them from `spawn_blocking`.

use arka_application::ports::SecretError;
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};

/// `errSecItemNotFound`.
const ITEM_NOT_FOUND: i32 = -25300;

fn unavailable(e: &security_framework::base::Error) -> SecretError {
    SecretError::Unavailable(e.to_string())
}

/// The data of the item, or `None` when there is no such item.
pub(crate) fn read(service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
    match generic_password(PasswordOptions::new_generic_password(service, account)) {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(None),
        Err(e) => Err(unavailable(&e)),
    }
}

/// Creates the item or replaces its data, without reading the old data.
pub(crate) fn write(service: &str, account: &str, data: &[u8]) -> Result<(), SecretError> {
    set_generic_password_options(
        data,
        PasswordOptions::new_generic_password(service, account),
    )
    .map_err(|e| unavailable(&e))
}

/// Removes the item; an absent item is not an error.
pub(crate) fn delete(service: &str, account: &str) -> Result<(), SecretError> {
    match delete_generic_password_options(PasswordOptions::new_generic_password(service, account)) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(()),
        Err(e) => Err(unavailable(&e)),
    }
}

/// Whether the item exists, looking at its attributes only.
pub(crate) fn exists(service: &str, account: &str) -> Result<bool, SecretError> {
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
    let mut query = ItemSearchOptions::new();
    query
        .class(ItemClass::generic_password())
        .service(service)
        .account(account)
        .load_attributes(true)
        .load_data(false)
        .limit(Limit::Max(1));
    match query.search() {
        Ok(items) => Ok(!items.is_empty()),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(false),
        Err(e) => Err(unavailable(&e)),
    }
}
