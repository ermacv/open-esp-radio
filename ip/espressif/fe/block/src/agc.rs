//! The front end's word of the receiver's automatic gain control.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::Index;

use crate::registers::Agc;

/// Complete `phy_agc_reg_init` adds this offset to parameter 120.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_AGC.
const PARAMETER_120_OFFSET: u8 = 0x50;

impl<P: Placement> Agc<P> {
    /// The front end's two writes in the middle of complete `phy_agc_reg_init`: the last index of
    /// the Wi-Fi table of the receive gain (`phy_param[121]`), then the shared table's
    /// (`phy_param[120]`) with its offset. Each is of seven bits, as the baseband's gain control
    /// holds one.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_AGC.
    pub fn set_gain_parameters(&mut self, wifi: Index<128>, shared: Index<128>) {
        self.modify_agc_parameter_control(|w| {
            w.set_bits_4_11_opaque(wifi.to_u8());
        });
        self.modify_agc_parameter_control(|w| {
            w.set_bits_12_19_opaque(shared.to_u8().wrapping_add(PARAMETER_120_OFFSET));
        });
    }
}
