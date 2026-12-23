//! Register-local cold MAC preparation and runtime start.

use oer_ip_espressif_wifi_mac_block::registers::core_enable_control::Bits4_7Opaque;
use oer_portable_machine_mmio::Fence;

use super::{MacPlacement, WifiRadioRegisters};

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// Hold the MAC through its configuration: its core's four gates closed,
    /// then its stop asked for. The opening ([`Self::prepare_mac_runtime`])
    /// ends the first, the MAC's release the second, once the walker has its
    /// ring.
    ///
    /// A departure from the vendor, by decision. The receiver is on here, ours
    /// and the vendor's (`HW_WIFIMAC_WORDS_ABOUT_A_START_20261223`), and the
    /// addresses, the policies and the ring are written one after another. The
    /// vendor's `hal_init` masks and clears the interrupts at this place and
    /// leaves the core running; ours runs nothing of the MAC on words half
    /// written. The bank is masked by its owner, and nothing stands in it.
    ///
    /// SOURCE: BLOB_LIBPP_HAL_DISABLE_MAC for what closes the gates: the one
    /// function of the vendor's that does, and no function of its libraries
    /// calls it. BLOB_LIBPP_HAL_INIT_PREFIX for its start.
    pub fn hold_mac_runtime(&mut self) {
        self.mac
            .wifi_mac_core_enable
            .modify_core_enable_control(|w| {
                w.set_bits_4_7_opaque(Bits4_7Opaque::Disabled);
            });
        self.mac.wifi_mac_core_enable.order(Fence::All);
        self.request_mac_channel_stop_without_power_save();
    }

    /// Clock the prepared MAC core without releasing its runtime stop.
    /// SOURCE: BLOB_LIBPP_HAL_ENABLE_MAC. Runtime orders this edge before
    /// BASE while MAC RX remains held until the later live-walker resume.
    pub fn prepare_mac_runtime(&mut self) {
        self.mac
            .wifi_mac_core_enable
            .modify_core_enable_control(|w| {
                w.set_bits_4_7_opaque(Bits4_7Opaque::Enabled);
            });
        self.mac.wifi_mac_core_enable.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
