//! The PLLs' active-state power over host memory from the PMU's base.

use super::{ActivePower, PllPower, Plls, Power, Radio};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::WatchdogPause,
    instances,
    pmu::{
        dictionaries::{CpuStall, PadHold, PowerDown},
        hp_active_bias, hp_active_hp_ck_power, hp_active_hp_sys_cntl, hp_active_sysclk,
    },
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

#[test]
fn the_pll_power_reads_back_as_written() {
    let mut words = memory(0);
    let mut owner = ActivePower::<Plls, _>::host(&mut words).expect("memory holds the PMU");
    let power = PllPower {
        cpll: Power::On,
        cpll_i2c: Power::Off,
        bbpll: Power::Off,
        bbpll_i2c: Power::On,
        mpll: Power::On,
        mpll_i2c: Power::On,
    };
    owner.set_pll_power(power);
    assert_eq!(owner.pll_power(), power);
}

#[test]
fn setting_the_pll_power_changes_one_word_and_six_bits_at_most() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let before = memory(fill);
        let mut after = before.clone();
        let mut owner = ActivePower::<Plls, _>::host(&mut after).expect("memory holds the PMU");
        let current = owner.pll_power();
        owner.set_pll_power(PllPower {
            cpll: Power::from(!current.cpll.on()),
            cpll_i2c: Power::from(!current.cpll_i2c.on()),
            bbpll: Power::from(!current.bbpll.on()),
            bbpll_i2c: Power::from(!current.bbpll_i2c.on()),
            mpll: Power::from(!current.mpll.on()),
            mpll_i2c: Power::from(!current.mpll_i2c.on()),
        });
        drop(owner);
        let difference = changed(&before, &after);
        assert_eq!(difference.len(), 1, "one word changed");
        assert_eq!(
            difference[0].count_ones(),
            6,
            "the six PLL power bits alone"
        );
    }
}

/// The radio's stage powers the front end alone, and no PLL field.
#[test]
fn the_radio_s_stage_writes_the_front_end_s_bits_alone() {
    const FRONT_END: u32 = hp_active_hp_ck_power::BITS_0_3_OPAQUE_MASK
        | hp_active_hp_ck_power::HP_ACTIVE_XPD_BB_I2C_MASK;
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let before = memory(fill);
        let mut after = before.clone();
        let mut owner = ActivePower::<Radio, _>::host(&mut after).expect("memory holds the PMU");
        owner.enable_frontend_baseband_power();
        let word = owner.record_word();
        drop(owner);
        let difference = changed(&before, &after);
        assert!(difference.iter().all(|bits| bits & !FRONT_END == 0));
        assert_eq!(word & FRONT_END, FRONT_END);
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

/// The bootstrap puts the radio's bit at rest and leaves the PLLs' power.
#[test]
fn the_bootstrap_s_stage_puts_the_baseband_i2c_at_rest_alone() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let before = memory(fill);
        let mut after = before.clone();
        ActivePower::<Plls, _>::host(&mut after)
            .expect("memory holds the PMU")
            .rest_baseband_i2c();
        let mut expected = before.clone();
        oer_soc_espressif_esp32s31_pac::pmu::PmuActiveCkPower::host(&mut expected)
            .expect("memory holds the PMU")
            .modify_hp_active_hp_ck_power(|w| {
                w.clear_hp_active_xpd_bb_i2c();
            });
        assert_eq!(after, expected, "over {fill:#x}");
    }
}

/// The state's three words as the vendor's tables have them, whatever stood there:
/// the clock's gate, the C channel and the bias's power on, all else of the fields
/// off, the reserved bits as found, and no fourth word.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_ACTIVE_STATE.
#[test]
fn the_active_state_is_the_vendor_s_whole() {
    for fill in [0, u32::MAX, 0x5a5a_a5a5] {
        let before = memory(fill);
        let mut after = before.clone();
        let mut owner = ActivePower::<Plls, _>::host(&mut after).expect("memory holds the PMU");
        owner.set_state();
        let clock = owner.part.read_hp_active_sysclk();
        assert!(clock.hp_active_icg_sys_clock_en(), "{fill:#x}");
        assert!(!clock.hp_active_dig_sys_clk_no_div());
        assert!(!clock.hp_active_sys_clk_slp_sel());
        assert!(!clock.hp_active_icg_slp_sel());
        assert_eq!(clock.hp_active_dig_sys_clk_sel().get(), 0, "the crystal");
        let control = owner.part.read_hp_active_hp_sys_cntl();
        assert!(control.hp_active_c_channel());
        assert!(!control.hp_active_uart_wakeup_en());
        assert_eq!(control.hp_active_lp_pad_hold_all(), PadHold::Released);
        assert_eq!(control.hp_active_hp_pad_hold_all(), PadHold::Released);
        assert!(!control.hp_active_dig_pad_slp_sel());
        assert_eq!(control.hp_active_dig_pause_wdt(), WatchdogPause::Running);
        assert_eq!(control.hp_active_dig_cpu_stall(), CpuStall::Running);
        let bias = owner.part.read_hp_active_bias();
        assert!(bias.hp_active_xpd_bias());
        assert_eq!(bias.hp_active_dbg_atten().get(), 0);
        assert_eq!(bias.hp_active_pd_cur(), PowerDown::Powered);
        assert!(!bias.sleep());
        drop(owner);
        // Of each word only the fields its list names may change.
        let difference = changed(&before, &after);
        assert_eq!(difference.len(), 3, "three words");
        let named = [
            hp_active_hp_sys_cntl::FIELDS,
            hp_active_bias::FIELDS,
            hp_active_sysclk::FIELDS,
        ];
        for (bits, named) in difference.iter().zip(named) {
            assert_eq!(bits & !named, 0, "a reserved bit of {fill:#x}");
        }
    }
}
