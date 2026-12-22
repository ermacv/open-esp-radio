//! The PLLs' active-state power over host memory from the PMU's base.

use super::{ActivePower, PllPower, Plls, Power, Radio};
use oer_soc_espressif_esp32s31_pac::instances;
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

#[test]
fn the_pll_power_reads_back_as_written() {
    let mut words = memory(0);
    let mut owner = ActivePower::<Plls, _>::host(&mut words).expect("memory holds the PMU");
    let power = PllPower {
        cpll: Power::On,
        cpll_i2c: Power::Off,
        mpll: Power::On,
        mpll_i2c: Power::On,
    };
    owner.set_pll_power(power);
    assert_eq!(owner.pll_power(), power);
}

#[test]
fn setting_the_pll_power_changes_one_word_and_four_bits_at_most() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let before = memory(fill);
        let mut after = before.clone();
        let mut owner = ActivePower::<Plls, _>::host(&mut after).expect("memory holds the PMU");
        let current = owner.pll_power();
        owner.set_pll_power(PllPower {
            cpll: Power::from(!current.cpll.on()),
            cpll_i2c: Power::from(!current.cpll_i2c.on()),
            mpll: Power::from(!current.mpll.on()),
            mpll_i2c: Power::from(!current.mpll_i2c.on()),
        });
        drop(owner);
        let difference = changed(&before, &after);
        assert_eq!(difference.len(), 1, "one word changed");
        assert_eq!(
            difference[0].count_ones(),
            4,
            "the four PLL power bits alone"
        );
    }
}

/// The radio's stage powers the front end alone: bits 3:0 and 22, and no
/// PLL field.
#[test]
fn the_radio_s_stage_writes_the_front_end_s_bits_alone() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let before = memory(fill);
        let mut after = before.clone();
        let mut owner = ActivePower::<Radio, _>::host(&mut after).expect("memory holds the PMU");
        owner.enable_frontend_baseband_power();
        let word = owner.record_word();
        drop(owner);
        let difference = changed(&before, &after);
        assert!(difference.iter().all(|bits| bits & !0x0040_000f == 0));
        assert_eq!(word & 0x0040_000f, 0x0040_000f);
    }
}

/// The take-down's write: the baseband's analog-I²C power off, the PLLs'
/// power and every other field as they were.
#[test]
fn the_radio_s_stage_takes_the_baseband_i2c_power_down_alone() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let mut words = memory(fill);
        let mut owner = ActivePower::<Radio, _>::host(&mut words).expect("memory holds the PMU");
        owner.enable_frontend_baseband_power();
        let plls = |owner: &ActivePower<Radio, _>| {
            let word = owner.part.read_hp_active_hp_ck_power();
            (
                word.hp_active_xpd_cpll(),
                word.hp_active_xpd_cpll_i2c(),
                word.hp_active_xpd_mpll(),
                word.hp_active_xpd_mpll_i2c(),
            )
        };
        let before = (owner.record_word(), plls(&owner));
        owner.disable_frontend_baseband_i2c_power();
        assert!(!owner.frontend_baseband_i2c_powered());
        assert_eq!(plls(&owner), before.1, "the PLLs' power kept");
        assert_eq!(
            (before.0 ^ owner.record_word()).count_ones(),
            1,
            "one field changed"
        );
    }
}
