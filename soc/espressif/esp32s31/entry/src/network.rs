//! What the entry gives an image's network: the program's rights, by which its
//! networks' brands are claimed, and a clock of the hart's cycles for what they count.

use core::marker::PhantomData;

use oer_protocols_network_runtime::{Reading, ReadingClock};
pub use oer_soc_espressif_esp32s31_hal::system::root::{ProgramRight, ProgramRights};

/// The cycle counter of the hart that reads it, as the clock of a network's
/// counts (`GroupPeripherals::cycles`). It stays on its hart.
pub struct Cycles {
    _hart: PhantomData<*mut ()>,
}

impl Cycles {
    pub(crate) const fn new() -> Self {
        Self { _hart: PhantomData }
    }
}

impl ReadingClock for Cycles {
    fn reading(&mut self) -> Reading {
        Reading::new(oer_portable_machine_riscv::cycle64())
    }
}
