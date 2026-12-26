#![no_std]
#![forbid(unsafe_code)]
use core::marker::PhantomPinned;
use oer_portable_memory_placement::pinned;

pub struct Stays(pub u8, pub PhantomPinned);

// The name is the pin's: no name is left for the value itself.
pub fn named(value: Stays) -> u8 {
    pinned!(mut stays = value);
    #[cfg(ui_reject)]
    let _inside = stays.as_mut().get_mut(); // ui-error: E0277
    let read = stays.as_mut().as_ref().0;
    #[cfg(ui_reject)]
    let _out: Stays = stays; // ui-error: E0308
    read
}
