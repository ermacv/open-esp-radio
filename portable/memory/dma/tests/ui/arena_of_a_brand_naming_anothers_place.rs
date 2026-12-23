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

oer_portable_memory_dma::arena! {
    pub Tx: window Window, count 4, size 64, floor 0,
        placed by place in ".dma.bss.ui_tx";
}

pub type RxArena = Arena<Rx, 256>;
pub type TxArena = Arena<Tx, 256>;

pub enum Mine {}

/// A brand written by hand, naming another brand's place.
impl Brand for Mine {
    type Window = Window;
    const COUNT: usize = 4;
    const SIZE: usize = 64;
    const FLOOR: usize = 8;
    type Place = ArenaPlace<Rx, 256>;
    const PLACE: &'static DmaStatic<Self::Place> = <Rx as Brand>::PLACE;
}

pub fn taken() -> bool {
    #[cfg(ui_reject)]
    return Arena::<Mine, 256>::claim().is_some(); // ui-error: E0599
    #[cfg(not(ui_reject))]
    RxArena::claim().is_some()
}
