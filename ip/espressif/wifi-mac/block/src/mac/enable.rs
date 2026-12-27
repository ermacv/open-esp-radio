//! The hold of the MAC through its configuration, and its core's opening.

use oer_portable_machine_mmio::{Fence, Placement};

use super::Mac;
use crate::registers::core_enable_control::Bits4_7Opaque;

impl<P: Placement> Mac<P> {
    /// Hold the MAC through its configuration: its core's four gates closed,
    /// then its stop asked for. The opening ([`Self::open_core`])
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
    pub(crate) fn hold(&mut self) {
        self.core_enable.modify_core_enable_control(|w| {
            w.set_bits_4_7_opaque(Bits4_7Opaque::Disabled);
        });
        self.core_enable.order(Fence::All);
        self.request_stop_without_power_save();
    }

    /// Clock the prepared MAC core without releasing its runtime stop.
    /// SOURCE: BLOB_LIBPP_HAL_ENABLE_MAC. Runtime orders this edge before
    /// BASE while MAC RX remains held until the later live-walker resume.
    pub(crate) fn open_core(&mut self) {
        self.core_enable.modify_core_enable_control(|w| {
            w.set_bits_4_7_opaque(Bits4_7Opaque::Enabled);
        });
        self.core_enable.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
