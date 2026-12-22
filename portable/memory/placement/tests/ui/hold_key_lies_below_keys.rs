#![no_std]
use oer_portable_memory_placement::{HoldKey, KEYS};
#[cfg(not(ui_reject))]
pub const KEY: HoldKey = match HoldKey::new(KEYS - 1) {
    Ok(key) => key,
    Err(_) => panic!("a hold key lies below KEYS"),
};
#[cfg(ui_reject)]
pub const KEY: HoldKey = match HoldKey::new(KEYS) {
    Ok(key) => key,
    Err(_) => panic!("a hold key lies below KEYS"), // ui-error: E0080: evaluation panicked: a hold key lies below KEYS
};
