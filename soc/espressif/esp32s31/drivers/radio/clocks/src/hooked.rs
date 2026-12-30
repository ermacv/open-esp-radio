//! The clocks over a hook, for the tests of whoever holds a module of them.

use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_soc_espressif_esp32s31_hal::system::radio_parts::hooked::{parts, reference};
/// The modules of the modem's clocks, by which a test asks what is held.
pub use oer_soc_espressif_esp32s31_knowledge::modem_clock::ModemClockModule;

use crate::{RadioClocks, places::ClockPlaces};

/// The radio's clocks over the memories of `log`, nothing held.
pub fn clocks<H: Hook>(log: &H) -> RadioClocks<HookedPlaces<'_, H>> {
    RadioClocks::new(parts(log).radio_clocks, reference(log))
}

/// Whether `module` is held, which the clocks tell a test alone: a guard is what a product knows it by.
pub fn holds<P: ClockPlaces>(clocks: &RadioClocks<P>, module: ModemClockModule) -> bool {
    clocks.holds(module)
}
