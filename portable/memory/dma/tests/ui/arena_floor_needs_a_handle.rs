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
        placed by place in ".dma.bss.ui_floor", for Program;
}

pub type RxArena = Arena<Rx, 512>;

/// The floor of a held buffer is copied out.
pub fn held(arena: &RxArena, handle: &Handle<Rx>) -> [u8; 64] {
    arena.floor(handle).copy()
}

/// A lent buffer is the hardware's: there is no handle to ask its floor by.
#[cfg(ui_reject)]
pub fn lent(arena: &RxArena, lent: &BufferIndex<Rx>) -> [u8; 64] {
    arena.floor(lent).copy() // ui-error: E0308
}
