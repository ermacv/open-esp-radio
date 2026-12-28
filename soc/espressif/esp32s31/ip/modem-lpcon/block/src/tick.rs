//! The tick of the modem's power side.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::modem_lpcon::{ModemLpconPhyTick, tick_conf};

use crate::Placed;

/// The tick that the modem's power side counts by the crystal, the PHY's to set.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PhyTick<P: Placement = Placed>(ModemLpconPhyTick<P>);

impl<P: Placement> PhyTick<P> {
    /// Own the tick's word. No MMIO.
    pub const fn new(part: ModemLpconPhyTick<P>) -> Self {
        Self(part)
    }

    /// Count a tick by the chip's 40 MHz crystal. Complete `phy_get_xtal_freq` replaces the low
    /// six bits alone with the crystal's megahertz less one.
    ///
    /// SOURCE: BLOB_LIBPHY_PHY_GET_XTAL_FREQ. The 40 MHz crystal counts from zero.
    pub fn count_40mhz_crystal(&mut self) {
        self.0.modify_tick_conf(|w| {
            w.set_modem_pwr_tick_target(U32::constant::<39>());
        });
    }

    /// The tick as it stands: an observation.
    pub fn read(&self) -> tick_conf::R {
        self.0.read_tick_conf()
    }
}
