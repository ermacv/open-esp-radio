//! Owned PMU atoms and the family analog-I2C power port.

use crate::system::owner::SharedPhyAccess;
use oer_soc_espressif_family_radio_phy::analog_i2c::AnalogI2cPowerAccess;

/// Exclusive borrowed PMU atoms; no register or restore authority escapes.
pub struct PowerPort<'a, T: ?Sized>(&'a mut T);

/// Borrow the current PHY owner's power atoms for a family operation.
pub fn power_port<T: SharedPhyAccess + ?Sized>(owner: &mut T) -> PowerPort<'_, T> {
    PowerPort(owner)
}

// The family port's one translation of its flags into the atoms.
impl<T: SharedPhyAccess + ?Sized> AnalogI2cPowerAccess for PowerPort<'_, T> {
    fn set_rf_circuit_power(&mut self, enabled: bool) {
        if enabled {
            SharedPhyAccess::power_on_rf_circuits(self.0);
        } else {
            SharedPhyAccess::power_off_rf_circuits(self.0);
        }
    }

    /// The tie is a write trigger: its release writes nothing.
    // REDUNDANT: the vendor's read of `IMM_HP_CK_POWER_0` and its write of
    // the word with bit 28 zero, at each release and each set
    // (`phy_open_i2c_xpd_new`, `phy_xpd_rf_new`), which this code does not
    // repeat. HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212: the word read zero
    // after a write of bit 28 and after the vendor's clearing write. Not
    // known: whether a write of zero in bit 28 acts on the tie it drives;
    // no observable of the tie was read, so the release stays a write of
    // nothing, as the trigger class gives it. The owner's word, 2026-12-13:
    // the departure is accepted (tasks/671).
    fn set_bb_i2c_power_tie(&mut self, enabled: bool) {
        if enabled {
            SharedPhyAccess::tie_baseband_i2c_power(self.0);
        }
    }
}

/// Clear the RF-circuit power image inside complete `phy_xpd_rf_new`.
///
/// The surrounding close transaction owns the adjacent baseband, I2C and
/// clock operations; this leaf performs only the instruction-evidenced PMU
/// update.
pub fn power_off_rf_circuits(registers: &mut impl SharedPhyAccess) {
    SharedPhyAccess::power_off_rf_circuits(registers);
}

/// `phy_xpd_rf_new`'s write of zero to the PMU's immediate clock ties.
// REDUNDANT: the vendor's write of `IMM_HP_CK_POWER_0` as zero after the RF
// circuits' power, at the close (`phy_xpd_rf_new`). Every field of the word
// is a write trigger (S31_PMU_HEADERS) and the word read zero after the
// vendor's clearing write (HW_S31_PMU_TIE_BB_I2C_READS_ZERO_20261212), so a
// zero looks to start nothing. Not known: whether a write of zero has an
// effect the header does not name; it stays until a stand run shows the
// close without it. The vendor's read of the word before it, whose value
// nothing uses, is not repeated: the model has no read of a word of write
// triggers.
pub fn clear_immediate_clock_power(registers: &mut impl SharedPhyAccess) {
    SharedPhyAccess::clear_immediate_clock_power(registers);
}

/// Complete the ROM frontend/baseband clock leaf after internal radio gates.
///
/// SOURCE\[complete rev0 ROM `phy_open_fe_bb_clk`]. The PMU update is the
/// fourth and final operation; the first three undocumented radio gates are
/// executed by the recovered radio PAC before this call.
pub fn enable_frontend_baseband_power(registers: &mut impl SharedPhyAccess) {
    SharedPhyAccess::enable_frontend_baseband_power(registers);
}

#[cfg(test)]
mod tests;
