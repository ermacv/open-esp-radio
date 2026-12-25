#![no_std]
use oer_portable_memory_dma::arena::*;
use oer_portable_memory_dma::{DmaWindow, placed::DmaStatic};
use oer_portable_memory_placement::Program;

pub struct Window;

impl DmaWindow for Window {
    const RANGE: core::ops::Range<u32> = 0x4000_0000..0x4010_0000;
}

macro_rules! place {
    (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
        // SAFETY: the cases publish no address to any hardware.
        static $name: DmaStatic<$right, $ty> = unsafe { DmaStatic::placed() };
    };
}

oer_portable_memory_dma::arena! {
    pub Rx: window Window, count 4, size 128, floor 64,
        placed by place in ".dma.bss.ui_inspect", for Program;
}

pub type RxArena = Arena<Rx, 512>;

/// A borrowed release lends a shared handle for the call: its bytes read.
pub fn read(arena: &RxArena, quiet: &Quiet<'_, Rx>) -> usize {
    arena.inspect(quiet, |handle| arena.bytes(handle).len())
}

/// Its bytes are not written through it.
#[cfg(ui_reject)]
pub fn write(arena: &RxArena, quiet: &Quiet<'_, Rx>) {
    arena.inspect(quiet, |handle| arena.bytes_mut(handle).fill(0)); // ui-error: E0308
}

/// It does not outlive the call.
#[cfg(ui_reject)]
pub fn keep<'a>(arena: &RxArena, quiet: &Quiet<'_, Rx>, kept: &mut Option<&'a Handle<Rx>>) {
    arena.inspect(quiet, |handle| *kept = Some(handle)); // ui-error: E0521
}
