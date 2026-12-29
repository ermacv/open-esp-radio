#![no_std]
use oer_portable_machine_mmio::{At, Block, Instance, Registers};

pub struct First;
impl Instance for First {
    const BASE: usize = 0x1000;
    const BYTES: usize = 0x1000;
}

pub struct Control;
impl Registers for Control {
    type Sharing = oer_portable_machine_mmio::sharing::Owned;
    const WORDS: &'static [usize] = &[0, 4];
}

#[cfg(not(ui_reject))]
pub fn take() -> Block<At<First>, Control> {
    // SAFETY: a test case no image runs.
    unsafe { oer_portable_machine_mmio::assume_owned() }
}

// Taking registers is the caller's unsafe promise.
#[cfg(ui_reject)]
pub fn take() -> Block<At<First>, Control> {
    oer_portable_machine_mmio::assume_owned() // ui-error: E0133
}
