//! The regulators over host memory from the PMU's base.

use super::CoreSupply;
use oer_portable_machine_mmio::Host;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    pmu::{PmuCoreSupply, hp_active_hp_regulator0},
};
use std::{vec, vec::Vec};

fn changed(before: &[u32], after: &[u32]) -> Vec<u32> {
    before
        .iter()
        .zip(after)
        .map(|(before, after)| before ^ after)
        .filter(|bits| *bits != 0)
        .collect()
}

fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::pmu::SIZE / 4]
}

fn supply(words: &mut [u32]) -> CoreSupply<Host<'_>> {
    CoreSupply::new(PmuCoreSupply::host(words).expect("memory holds the PMU"))
}

/// The harts' supply as the vendor's table has it, whatever stood there: the code
/// 26, driven by the register and not by the automatic voltage, the regulator on,
/// nothing for a sleep. One of the starts is what a program of the vendor's leaves:
/// the select at the automatic voltage.
///
/// SOURCE: ESP_IDF_4D80C1B2_S31_ACTIVE_REGULATOR, ESP_IDF_B30AD8BA_S31_PVT_GEAR.
#[test]
fn the_harts_supply_is_the_vendor_s_active_state() {
    for fill in [0, u32::MAX, 0xc667_f180, 0xd004_3580] {
        let before = memory(fill);
        let mut after = before.clone();
        let mut owner = supply(&mut after);
        owner.supply_harts();
        let word = owner.part.read_hp_active_hp_regulator0();
        assert!(word.dig_regulator0_dbias_sel(), "{fill:#x}");
        assert_eq!(word.hp_active_hp_regulator_dbias().get(), 26);
        assert!(word.hp_active_hp_regulator_xpd());
        assert!(!word.hp_active_hp_regulator_slp_connect_en());
        assert!(!word.hp_active_hp_regulator_slp_mem_xpd());
        assert!(!word.hp_active_hp_regulator_slp_logic_xpd());
        assert_eq!(word.hp_active_hp_regulator_slp_mem_dbias().get(), 0);
        assert_eq!(word.hp_active_hp_regulator_slp_logic_dbias().get(), 0);
        drop(owner);
        assert_eq!(changed(&before, &after).len(), 1, "one word");
    }
}

/// The LP system's supply as the vendor's table has it, whatever stood there.
///
/// SOURCE: ESP_IDF_4D80C1B2_S31_ACTIVE_REGULATOR.
#[test]
fn the_lp_system_s_supply_is_the_vendor_s_active_state() {
    for fill in [0, u32::MAX, 0xc660_0000] {
        let before = memory(fill);
        let mut after = before.clone();
        let mut owner = supply(&mut after);
        owner.supply_lp_system();
        let word = owner.part.read_hp_sleep_lp_regulator0();
        assert_eq!(word.hp_sleep_lp_regulator_dbias().get(), 26, "{fill:#x}");
        assert!(word.hp_sleep_lp_regulator_xpd());
        assert!(!word.hp_sleep_lp_regulator_slp_xpd());
        assert_eq!(word.hp_sleep_lp_regulator_slp_dbias().get(), 0);
        drop(owner);
        assert_eq!(changed(&before, &after).len(), 1, "one word");
    }
}

/// The loop's codes, each its regulator's: the harts' 23 and the LP system's 31, as the
/// loop came to them.
///
/// SOURCE: HW_S31_VOLTAGE_MONITOR_20261224.
#[test]
fn a_reading_tells_the_harts_code_from_the_lp_system_s() {
    let mut words = memory(0);
    // As read on s31-b and s31-c with the loop running.
    words[hp_active_hp_regulator0::OFFSET / 4] = 0xd004_2ff0;
    let codes = supply(&mut words).loop_codes();
    assert_eq!((codes.harts.get(), codes.lp_system.get()), (23, 31));
}
