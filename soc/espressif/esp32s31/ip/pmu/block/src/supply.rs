//! The regulators that supply the harts' domain and the LP system in the active state
//! (`PMU.HP_ACTIVE_HP_REGULATOR0`, `PMU.HP_SLEEP_LP_REGULATOR0`): one device,
//! [`CoreSupply`].
//!
//! Each regulator has two codes: the PMU's register, and the one that the voltage
//! monitor's loop moves. A select says which drives. [`CoreSupply::supply_harts`] gives
//! the drive to the register, whatever stood there, and
//! [`CoreSupply::hand_to_loop`] to the loop.

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{instances, pmu::PmuCoreSupply};

#[cfg(test)]
mod tests;

/// The code of the regulators' output in the active state, the harts' domain's
/// and the LP system's alike: the one a sleep that keeps the crystal on keeps
/// too. The reset's is 24, at which the vendor raises no clock.
///
/// SOURCE: ESP_IDF_4D80C1B2_S31_ACTIVE_REGULATOR;
/// HW_S31_WORDS_AT_BOOT_20261224 (24 in the field at the image's entry).
pub const ACTIVE_OUTPUT: U32<5> = U32::constant::<26>();

/// The codes that drive the regulators while the loop has them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoopCodes {
    /// The harts' domain's.
    pub harts: U32<5>,
    /// The LP system's.
    pub lp_system: U32<5>,
}

/// The harts' and the LP system's regulators in the active state.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CoreSupply<P: Placement = At<instances::Pmu>> {
    part: PmuCoreSupply<P>,
}

/// Who drives the regulators of the harts' domain and of the LP system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Drive {
    /// The PMU's register, at the code that stands in it.
    Register,
    /// The voltage monitor's loop.
    Loop,
}

impl<P: Placement> CoreSupply<P> {
    /// The device over its partition.
    pub const fn new(part: PmuCoreSupply<P>) -> Self {
        Self { part }
    }

    /// Supply the harts' domain in the active state as the vendor's `pmu_init`
    /// does: the regulator on at [`ACTIVE_OUTPUT`], driven by this register's code,
    /// its sleep connection and its two sleep supplies off, their codes zero. One
    /// store, so that no field stands without another.
    ///
    /// The select is written because a reset of the harts' system keeps this word and
    /// not the voltage monitor: from such a reset until this store the harts run at the
    /// loop's last code, as the vendor's do.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_ACTIVE_REGULATOR,
    /// ESP_IDF_B30AD8BA_S31_PVT_GEAR; HW_S31_HARTS_SUPPLY_20261224 (the word is
    /// kept).
    pub fn supply_harts(&mut self) {
        self.part.modify_hp_active_hp_regulator0(|w| {
            w.set_dig_regulator0_dbias_sel()
                .clear_hp_active_hp_regulator_slp_connect_en()
                .clear_hp_active_hp_regulator_slp_mem_xpd()
                .clear_hp_active_hp_regulator_slp_logic_xpd()
                .set_hp_active_hp_regulator_xpd()
                .set_hp_active_hp_regulator_slp_mem_dbias(U32::constant::<0>())
                .set_hp_active_hp_regulator_slp_logic_dbias(U32::constant::<0>())
                .set_hp_active_hp_regulator_dbias(ACTIVE_OUTPUT);
        });
    }

    /// Supply the LP system in its active state as the vendor's `pmu_init` does: the
    /// regulator on at [`ACTIVE_OUTPUT`], its sleep supply off, the code zero. One
    /// store.
    ///
    /// The word is named for the HP system's sleep, but it is the LP system's
    /// active state, which holds while the harts run too. The light sleep writes
    /// the LP system's sleep state, another word.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_ACTIVE_REGULATOR.
    pub fn supply_lp_system(&mut self) {
        self.part.modify_hp_sleep_lp_regulator0(|w| {
            w.clear_hp_sleep_lp_regulator_slp_xpd()
                .set_hp_sleep_lp_regulator_xpd()
                .set_hp_sleep_lp_regulator_slp_dbias(U32::constant::<0>())
                .set_hp_sleep_lp_regulator_dbias(ACTIVE_OUTPUT);
        });
    }

    /// Give the drive of both regulators to the voltage monitor's loop: the register's
    /// code copied into the loop's by a pulse, while the register still drives, then the
    /// select. The loop starts from the code the harts run at.
    ///
    /// **A departure.** The vendor gives the pulse after a reset of the system's level
    /// alone and lets a loop's code live through the others. Ours gives it at every
    /// start, behind [`Self::supply_harts`], so that each start begins from one state.
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_PVT_LOOP (`pvt_dig_dbias_init`).
    pub fn hand_to_loop(&mut self) {
        self.part.trigger_hp_active_hp_regulator0_dig_dbias_init();
        // The pulse's end is this store's: a trigger is written as zero.
        self.part.modify_hp_active_hp_regulator0(|w| {
            w.clear_dig_regulator0_dbias_sel();
        });
    }

    /// Who drives the two regulators now. Writes nothing.
    pub fn driven_by(&self) -> Drive {
        if self
            .part
            .read_hp_active_hp_regulator0()
            .dig_regulator0_dbias_sel()
        {
            Drive::Register
        } else {
            Drive::Loop
        }
    }

    /// The codes that the loop has now, for a diagnostic record. Writes nothing.
    pub fn loop_codes(&self) -> LoopCodes {
        let word = self.part.read_hp_active_hp_regulator0();
        LoopCodes {
            harts: word.hp_dbias_vol(),
            lp_system: word.lp_dbias_vol(),
        }
    }
}
