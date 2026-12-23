//! What the entry gives an image's network: the image's one right to name its
//! networks' brands, and a clock of the hart's cycles for what they count.

use core::marker::PhantomData;

use oer_protocols_network_core::{ImageNetworks, Once};
use oer_protocols_network_runtime::{Reading, ReadingClock};
use oer_soc_espressif_esp32s31_hal::system::root::Root;

/// The image's one right, made where the library takes the chip: the root is
/// taken once, and so there is one of these.
pub struct TheImage(());

impl Once for TheImage {}

impl TheImage {
    /// The right of the image that took `_root`. The loan proves that the root was
    /// taken, and not that this is the first: what keeps the right one is that
    /// this has one call, in the library's `start`.
    pub(crate) const fn of(_root: &Root) -> Self {
        Self(())
    }
}

/// The rights to the brands of the image's networks
/// (`GroupPeripherals::networks`): the first is `ImageNetwork<TheImage>`.
pub type Networks = ImageNetworks<TheImage>;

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
