//! The front end's word of the receiver's automatic gain control.

use oer_portable_machine_mmio::Placement;

use crate::registers::Agc;

/// Complete `phy_agc_reg_init` adds this offset to parameter 120.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_AGC.
const PARAMETER_120_OFFSET: u8 = 0x50;

impl<P: Placement> Agc<P> {
    /// The front end's two writes in the middle of complete `phy_agc_reg_init`: `parameter_121`,
    /// then `parameter_120` with its offset, the last indices of the receive gain's tables as the
    /// vendor's `phy_param` holds them.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_AGC.
    pub fn set_gain_parameters(&mut self, parameter_121: u8, parameter_120: u8) {
        self.modify_agc_parameter_control(|w| {
            w.set_bits_4_11_opaque(parameter_121);
        });
        self.modify_agc_parameter_control(|w| {
            w.set_bits_12_19_opaque(parameter_120.wrapping_add(PARAMETER_120_OFFSET));
        });
    }
}
