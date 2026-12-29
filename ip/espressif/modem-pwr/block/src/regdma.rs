//! The REGDMA link that Wi-Fi runs with.

use crate::registers::regdma_control::ActiveLink;
use oer_portable_machine_mmio::{Fence, Placement};

use crate::registers::WifiWords;

impl<P: Placement> WifiWords<P> {
    /// Select the Wi-Fi no-power-save REGDMA link.
    pub fn select_wifi_no_power_save_regdma_link(&mut self) {
        self.modify_regdma_control(|w| {
            w.set_active_link(ActiveLink::WifiNoPowerSave);
        });
        self.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
