//! The receiver's path of the low rates.

use oer_portable_machine_mmio::Placement;

use crate::{
    clocked::Clocked,
    registers::{LowRateReceiver, dictionaries::LowRate},
};

impl<P: Placement> Clocked<'_, LowRateReceiver<P>> {
    /// Enable or disable the complete three-edge path of the low rates.
    ///
    /// SOURCE(esp32s31): complete rev0 ROM `phy_enable_low_rate` at `0x2f82_5210` and
    /// `phy_disable_low_rate` at `0x2f82_5230`, both size `0x20`. The two primary-word bits remain
    /// separate RMWs exactly as in ROM.
    pub fn set_low_rate(&mut self, state: LowRate) {
        self.division.modify_low_rate_primary_control(|w| {
            w.set_low_rate_enable_first(state);
        });
        self.division.modify_low_rate_primary_control(|w| {
            w.set_low_rate_enable_second(state);
        });
        self.division.modify_low_rate_secondary_control(|w| {
            w.set_low_rate_enable(state);
        });
    }
}
