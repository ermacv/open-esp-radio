#![no_std]
use oer_portable_memory_placement::pinned;

/// # Safety
/// Nobody may call it.
pub unsafe fn never() -> u8 {
    0
}

// The value's expression stands outside the statement's own `unsafe` block.
pub fn asked() {
    #[cfg(ui_reject)]
    pinned!(value = never()); // ui-error: E0133
    #[cfg(not(ui_reject))]
    pinned!(value = 0_u8);
    #[cfg(not(ui_reject))]
    let _ = value;
}
