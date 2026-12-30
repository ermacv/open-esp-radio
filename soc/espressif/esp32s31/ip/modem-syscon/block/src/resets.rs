//! The reset lines of the modem's blocks.

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::Reset,
    modem_syscon::{ModemSysconResets, ModemSysconResetsWifiMac},
};

use crate::Placed;

/// The line that holds the Wi-Fi MAC's block in its reset, lent.
pub type WifiMacLine<'l, P> = ModemSysconResetsWifiMac<'l, P>;

/// Lend the Wi-Fi MAC its line, of the resets' word itself: the MAC knows the line's one type, by the word's own place.
///
/// SOURCE: ESP_RADIO_7F914782_S31_WIFI_CLOCKS, S31_MODEM_SYSCON_STRUCT.
pub fn wifi_mac_line<P: Placement>(resets: &mut ModemSysconResets<P>) -> WifiMacLine<'_, P> {
    resets.lend().wifi_mac
}

/// The resets of the modem's blocks. Each block is lent its own line.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ModemResets<P: Placement = Placed>(ModemSysconResets<P>);

impl<P: Placement> ModemResets<P> {
    /// Own the resets' word. No MMIO.
    pub const fn new(part: ModemSysconResets<P>) -> Self {
        Self(part)
    }

    /// Pulse the Wi-Fi baseband's reset.
    ///
    /// SOURCE: ESP_IDF_7B9CC1AC_S31_MODEM_CLOCK, S31_MODEM_SYSCON_STRUCT.
    pub(crate) fn pulse_wifi_baseband(&mut self) {
        for state in [Reset::Asserted, Reset::Released] {
            self.0.lend().wifi_bb.set_block_reset(state);
        }
    }
}
