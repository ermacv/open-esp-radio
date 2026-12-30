//! What Wi-Fi's level stands on in the tests of this package: the clocks, and the PHY's own registers with their
//! write-back.

use oer_portable_machine_mmio::hook::{Hook, HookedPlaces};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{hooked::registers, registers::PhyRegisters};

use crate::hooked::{Below, below};

/// The clocks with nothing held and the PHY's words.
pub(crate) type ClocksAndPhy<P> = Below<P, PhyRegisters<P>>;

/// Both over `log`.
pub(crate) fn clocks_and_phy<H: Hook>(log: &H) -> ClocksAndPhy<HookedPlaces<'_, H>> {
    below(log, registers(log), PhyRegisters::write_back_in_the_mac)
}
