//! The circuit mode of the PHY's power detector, a field of the low-power system's
//! `LP_AON_CLKRST`; the detector's other words are the front end's.

#![forbid(unsafe_code)]

use oer_portable_values_bounded::bits::U32;

use crate::registers::access::{SharedPhyAccess, phy_blocks_mut};

/// Complete power-detector initialization and enable bodies select circuit
/// mode four.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR.
const INITIALIZATION_MODE: U32<3> = U32::constant::<4>();

/// Complete TX-calibration debug mode selects circuit mode two.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR.
const CALIBRATION_MODE: U32<3> = U32::constant::<2>();

/// The system register's edge that ends complete ROM `phy_pwdet_reg_init` and, through its
/// complete `phy_pwdet_sar2_init` callee, complete ROM `phy_en_pwdet`.
///
/// SOURCE\[rev0 ROM `phy_pwdet_reg_init` at `0x2f82_634a`, size `0x5c`; `phy_pwdet_sar2_init` at
/// `0x2f82_63a6`, size `0x34`].
pub fn select_initialization_mode(registers: &mut impl SharedPhyAccess) {
    phy_blocks_mut(registers)
        .lp_aon_clkrst
        .modify_rtc_sar2_pwdet_cct(|w| {
            w.set_rtc_sar2_pwdet_cct(INITIALIZATION_MODE);
        });
}

/// The system register's edge of complete ROM `phy_txcal_debuge_mode_`.
///
/// SOURCE\[rev0 ROM `phy_txcal_debuge_mode_` at `0x2f82_44fe`, size `0x56`].
pub fn select_calibration_mode(registers: &mut impl SharedPhyAccess) {
    phy_blocks_mut(registers)
        .lp_aon_clkrst
        .modify_rtc_sar2_pwdet_cct(|w| {
            w.set_rtc_sar2_pwdet_cct(CALIBRATION_MODE);
        });
}

#[cfg(test)]
mod tests {
    use oer_portable_values_bounded::bits::U32;

    use crate::{
        registers::access::phy_blocks_mut,
        registers::on_journal::{quiet, same_accesses},
    };

    #[test]
    fn each_circuit_mode_is_one_fresh_read_of_its_field() {
        // SOURCE: ROM_REV0_PHY_POWER_DETECTOR: mode four for initialization,
        // two for TX-calibration debug.
        for fill in [0, u32::MAX] {
            same_accesses(
                quiet,
                fill,
                |hardware| {
                    super::select_initialization_mode(hardware);
                    super::select_calibration_mode(hardware);
                },
                |hardware| {
                    let aon = &mut phy_blocks_mut(hardware).lp_aon_clkrst;
                    aon.modify_rtc_sar2_pwdet_cct(|w| {
                        w.set_rtc_sar2_pwdet_cct(U32::constant::<4>());
                    });
                    aon.modify_rtc_sar2_pwdet_cct(|w| {
                        w.set_rtc_sar2_pwdet_cct(U32::constant::<2>());
                    });
                },
            );
        }
    }
}
