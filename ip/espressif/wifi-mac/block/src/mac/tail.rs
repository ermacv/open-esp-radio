//! The MAC's own edges of `hal_init`'s tail, before its priorities.

use oer_portable_machine_mmio::Placement;

use super::Mac;
use crate::registers::rx_csi_control::{Bits0_7Opaque, Bits8_15Opaque};

impl<P: Placement> Mac<P> {
    /// The tail's first three edges. After them the vendor sets the walker's
    /// beacon reload, its owner's, and starts the timer's update by the slow
    /// clock, which lies in another block: the preparation makes both.
    ///
    /// The vendor's publication of the station's interrupt mask before them is
    /// the bank's owner's, when it opens the bank.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_init`, offsets
    /// `0xcc..0x12a`.
    pub(crate) fn init_tail(&mut self) {
        // This is deliberately a repeated edge: mac_txrx_init already set the
        // same bit, and complete hal_init samples and sets it again here.
        self.txrx_prefix.modify_txrx_prefix_feature_edges(|w| {
            w.set_bit_28_opaque();
        });

        // Keep the fresh-read byte replacements separate and in blob order.
        self.rx_csi_control.modify_rx_csi_control(|w| {
            w.set_bits_0_7_opaque(Bits0_7Opaque::Initialized);
        });
        self.rx_csi_control.modify_rx_csi_control(|w| {
            w.set_bits_8_15_opaque(Bits8_15Opaque::Initialized);
        });
    }
}

#[cfg(test)]
mod tests;
