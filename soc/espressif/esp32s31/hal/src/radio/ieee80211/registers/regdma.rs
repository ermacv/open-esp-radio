//! The REGDMA link that Wi-Fi runs with.

use oer_ip_espressif_modem_pwr_block::registers::regdma_control::ActiveLink;
use oer_portable_machine_mmio::{Fence, Placement};

use super::WifiPowerWords;

impl<P: Placement> WifiPowerWords<P> {
    /// Select the Wi-Fi no-power-save REGDMA link.
    pub(crate) fn select_wifi_no_power_save_regdma_link(&mut self) {
        self.words.modify_regdma_control(|w| {
            w.set_active_link(ActiveLink::WifiNoPowerSave);
        });
        self.words.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
