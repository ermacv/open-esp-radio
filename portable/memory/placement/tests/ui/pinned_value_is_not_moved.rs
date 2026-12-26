#![no_std]
#![forbid(unsafe_code)]
use core::marker::PhantomPinned;
use oer_portable_memory_placement::pinned;

pub struct Stays(pub u8, pub PhantomPinned);

pub fn moved(value: Stays) -> u8 {
    pinned!(mut stays = value);
    #[cfg(ui_reject)]
    let _out = *stays; // ui-error: E0507
    #[cfg(ui_reject)]
    let _again = value; // ui-error: E0382
    #[cfg(ui_reject)]
    let _inside: &mut Stays = &mut stays; // ui-error: E0596
    stays.as_mut().as_ref().0
}
