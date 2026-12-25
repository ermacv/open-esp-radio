#![no_std]
use oer_portable_memory_dma::arena::*;
use oer_portable_memory_dma::{DmaWindow, placed::DmaStatic};
use oer_portable_memory_placement::{Next, Program};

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

#[cfg(not(ui_reject))]
oer_portable_memory_dma::arena! {
    pub Tx: window Window, count 4, size 64, floor 60,
        placed by place in ".dma.bss.ui_tx", for Next<Program>;
}

// The shared bytes leave the CPU no region: refused where the brand is
// declared.
#[cfg(ui_reject)]
oer_portable_memory_dma::arena! { // ui-error: E0080
    pub Tx: window Window, count 4, size 64, floor 64,
        placed by place in ".dma.bss.ui_tx", for Next<Program>;
}

pub type RxArena = Arena<Rx, 256>;
pub type TxArena = Arena<Tx, 256>;

