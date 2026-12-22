//! Owned ESP32-S31 RX-DCO control-field access.
//!
//! The primary source is complete pinned
//! `libphy.a[phy_rx_cal.o]::phy_xtal_duty_cal`, size `0x3a6`. Complete rev0
//! ROM `phy_pbus_rx_dco_cal` at `0x2f82_8f44`, size `0x228`, independently
//! uses the same field around its bounded measurement graph: it clears the
//! field before the measurement and writes it after. The field's value
//! outside a calibration is a stand fact ([`CONTROL_LEFT`]), so the write
//! after is of that known value, never of one read before.

use crate::system::owner::SharedPhyAccess;

use oer_portable_values_bounded::bits::U32;

/// The RX-DCO control field as every calibration leaves it: the value it
/// held at every point a stand run read it, a calibration's own included.
/// SOURCE: HW_S31_RX_DCO_CONTROL_ZERO_20261203.
const CONTROL_LEFT: U32<2> = U32::constant::<0>();

/// Clear the RX-DCO control field with one fresh RMW: a calibration's
/// set-up.
/// SOURCE: BLOB_LIBPHY_PHY_XTAL_DUTY_CAL, ROM_REV0_PHY_RX_DCO_CAL.
pub fn clear_control(registers: &mut impl SharedPhyAccess) {
    crate::phy_blocks_mut(registers)
        .phy_rx_dco_oracle
        .modify_control(|w| {
            w.set_bits_22_23_opaque(U32::constant::<0x0>());
        });
}

/// Leave the RX-DCO control field as every calibration leaves it
/// ([`CONTROL_LEFT`]) with one fresh RMW: a calibration's take-down, where
/// the vendor writes back what it saved.
/// SOURCE: BLOB_LIBPHY_PHY_XTAL_DUTY_CAL, ROM_REV0_PHY_RX_DCO_CAL.
pub fn leave_control(registers: &mut impl SharedPhyAccess) {
    crate::phy_blocks_mut(registers)
        .phy_rx_dco_oracle
        .modify_control(|w| {
            w.set_bits_22_23_opaque(CONTROL_LEFT);
        });
}

/// Read the RX-DCO calibration-control field (fe `CONTROL`, bits 23:22)
/// through the current owner, as the PAC types it: one read, no write. A
/// probe's reading of what the hardware holds.
pub fn observe_control(registers: &impl SharedPhyAccess) -> U32<2> {
    crate::phy_blocks(registers)
        .phy_rx_dco_oracle
        .read_control()
        .bits_22_23_opaque()
}
