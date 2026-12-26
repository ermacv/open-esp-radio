#![no_std]
#![forbid(unsafe_code)]
use core::{marker::PhantomPinned, pin::Pin};
use oer_portable_memory_placement::pinned;

pub struct Stays(pub PhantomPinned);

// A `&mut T` is itself what is pinned: its owner may move the `T` again
// (rust-lang/rust#153438).
pub fn through<'v>(value: &'v mut Stays) {
    pinned!(reference = value);
    #[cfg(ui_reject)]
    let _behind: Pin<&mut Stays> = reference; // ui-error: E0308
    #[cfg(not(ui_reject))]
    let _itself: Pin<&mut &'v mut Stays> = reference;
}

#[cfg(ui_reject)]
pub fn asked(value: &mut Stays) {
    fn wants(_: Pin<&mut Stays>) {}
    pinned!(reference = value);
    wants(reference); // ui-error: E0308
}
