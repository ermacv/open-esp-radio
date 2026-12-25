#![no_std]
use oer_portable_memory_dma::arena::*;
use oer_portable_memory_dma::{DmaWindow, placed::DmaStatic};
use oer_portable_memory_placement::{Next, Program, Right};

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
    pub Rx: window Window, count 4, size 64, floor 8,
        placed by place in ".dma.bss.ui_rx", for Program;
}

oer_portable_memory_dma::arena! {
    pub Tx: window Window, count 4, size 64, floor 0,
        placed by place in ".dma.bss.ui_tx", for Next<Program>;
}

pub type RxArena = Arena<Rx, 256>;
pub type TxArena = Arena<Tx, 256>;

/// A second static of the place's type, placed by hand.
// SAFETY: the case publishes no address to any hardware.
static OTHER: DmaStatic<Next<Next<Program>>, ArenaPlace<Rx, 256>> = unsafe { DmaStatic::placed() };

pub fn second(right: Right<Program>, other: Right<Next<Next<Program>>>) -> (RxArena, Fresh<Rx>) {
    #[cfg(ui_reject)]
    let _ = RxArena::new(OTHER.take(other)); // ui-error: E0599
    #[cfg(not(ui_reject))]
    let _ = OTHER.take(other);
    RxArena::claim(right)
}
