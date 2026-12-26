#![no_std]
#![forbid(unsafe_code)]
use oer_portable_memory_placement::pinned;

// A type said by the caller would ask the compiler to see through a reference.
pub fn typed(value: &mut u8) {
    #[cfg(ui_reject)]
    pinned!(reference: core::pin::Pin<&mut u8> = value); // ui-error: no rules expected `:`
    #[cfg(not(ui_reject))]
    pinned!(reference = value);
    #[cfg(not(ui_reject))]
    let _ = reference;
}
