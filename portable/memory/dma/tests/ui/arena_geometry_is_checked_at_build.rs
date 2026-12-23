#![no_std]
use oer_portable_memory_dma::arena::*;
use oer_portable_memory_dma::{DmaWindow, placed::DmaStatic};

pub struct Window;

impl DmaWindow for Window {
    const RANGE: core::ops::Range<u32> = 0x4000_0000..0x4010_0000;
}

macro_rules! place {
    (static $name:ident: $ty:ty = zeroed in $section:literal;) => {
        // SAFETY: the cases publish no address to any hardware.
        static $name: DmaStatic<$ty> = unsafe { DmaStatic::placed() };
    };
}

oer_portable_memory_dma::arena! {
    pub Rx: window Window, count 4, size 64, floor 8,
        placed by place in ".dma.bss.ui_rx";
}

#[cfg(not(ui_reject))]
oer_portable_memory_dma::arena! {
    pub Tx: window Window, count 4, size 64, floor 60,
        placed by place in ".dma.bss.ui_tx";
}

// The shared bytes leave the CPU no region: refused where the brand is
// declared.
#[cfg(ui_reject)]
oer_portable_memory_dma::arena! { // ui-error: E0080
    pub Tx: window Window, count 4, size 64, floor 64,
        placed by place in ".dma.bss.ui_tx";
}

pub type RxArena = Arena<Rx, 256>;
pub type TxArena = Arena<Tx, 256>;

