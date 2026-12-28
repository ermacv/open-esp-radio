//! The digital correction of the receiver's DC offset: the field that a calibration holds clear
//! while it measures.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::registers::ReceiveDcOffset;

/// The field as every calibration leaves it: the value it held at every point a stand run read it,
/// a calibration's own included.
///
/// SOURCE(esp32s31): HW_S31_RX_DCO_CONTROL_ZERO_20261203.
const CONTROL_LEFT: U32<2> = U32::constant::<0>();

impl<P: Placement> ReceiveDcOffset<P> {
    /// Clear the field with one fresh read-modify-write: a calibration's set-up.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_XTAL_DUTY_CAL, ROM_REV0_PHY_RX_DCO_CAL.
    pub fn clear_control(&mut self) {
        self.modify_control(|w| {
            w.set_bits_22_23_opaque(U32::constant::<0x0>());
        });
    }

    /// Leave the field as every calibration leaves it with one fresh read-modify-write: a
    /// calibration's take-down, where the vendor writes back what it saved.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_XTAL_DUTY_CAL, ROM_REV0_PHY_RX_DCO_CAL.
    pub fn leave_control(&mut self) {
        self.modify_control(|w| {
            w.set_bits_22_23_opaque(CONTROL_LEFT);
        });
    }

    /// The field as it stands: one read, for a diagnostic.
    pub fn observe_control(&self) -> U32<2> {
        self.read_control().bits_22_23_opaque()
    }
}
