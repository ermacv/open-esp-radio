//! The REGDMA link that Wi-Fi runs with.

use oer_portable_machine_mmio::{Fence, Placement};
use oer_soc_espressif_esp32s31_pac::modem_pwr::regdma_control::ActiveLink;

use super::WifiPowerWords;

impl<P: Placement> WifiPowerWords<P> {
    /// Select the Wi-Fi no-power-save REGDMA link.
    pub(crate) fn select_wifi_no_power_save_regdma_link(&mut self) {
        self.regdma_control.modify_regdma_control(|w| {
            w.set_active_link(ActiveLink::WifiNoPowerSave);
        });
        self.regdma_control.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
