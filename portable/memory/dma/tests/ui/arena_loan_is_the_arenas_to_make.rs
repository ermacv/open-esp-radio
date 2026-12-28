#![no_std]
use oer_portable_memory_dma::arena::*;
use oer_portable_memory_placement::{UncachedRef, UncachedShared};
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
    pub Rx: window Window, count 4, size 64, floor 8,
        placed by place in ".dma.bss.ui_loan", for Program;
}

pub type RxArena = Arena<Rx, 256>;

pub static SET: UncachedShared<HandleSet<Rx>> = UncachedShared::placed(HandleSet::new());

pub struct Port;

impl Home for Port {
    type Brand = Rx;
    const SET: UncachedRef<HandleSet<Rx>> = SET.shared();
    fn came() {}
}

/// An arena lends out of its own place.
pub fn lent(arena: &RxArena, handle: Handle<Rx>) -> Loan<Port, 256> {
    arena.loan(arena.hold(handle))
}

/// Anybody can have a place of the brand's type, which is no place of its handles: it gives no
/// bytes for one, and no loan is made over it.
#[cfg(ui_reject)]
pub fn of_another_place(
    place: &'static ArenaPlace<Rx, 256>,
    mut handle: Handle<Rx>,
    held: Held<Port>,
) -> Loan<Port, 256> {
    let _ = place.bytes(&handle); // ui-error: E0624
    let _ = place.bytes_mut(&mut handle); // ui-error: E0624
    Loan::of(place, held) // ui-error: E0624
}

/// The bytes are the loan's: they do not outlive it.
#[cfg(ui_reject)]
pub fn outlived(loan: Loan<Port, 256>) -> &'static [u8] {
    loan.bytes() // ui-error: E0515
}
