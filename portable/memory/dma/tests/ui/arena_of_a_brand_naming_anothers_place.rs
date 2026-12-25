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

pub enum Mine {}

/// A brand written by hand, naming another brand's place.
impl Brand for Mine {
    type Window = Window;
    const COUNT: usize = 4;
    const SIZE: usize = 64;
    const FLOOR: usize = 8;
    type Place = ArenaPlace<Rx, 256>;
    type Right = <Rx as Brand>::Right;
    const PLACE: &'static DmaStatic<Self::Right, Self::Place> = <Rx as Brand>::PLACE;
}

pub fn taken(right: Right<Program>) {
    #[cfg(ui_reject)]
    let _ = Arena::<Mine, 256>::claim(right); // ui-error: E0599
    #[cfg(not(ui_reject))]
    let _ = RxArena::claim(right);
}
