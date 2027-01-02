//! What a sleep's state and its request leave in the words, over host memory.

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::{self as pac, dictionaries::PmuWakeSources, instances};

use super::{Depth, RawOutcome, SleepClocks, SleepControl, SleepState, WakeBy};

/// The unit's words, each `fill`.
fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::pmu::SIZE.div_ceil(4)]
}

/// What the state to `depth` leaves over words that are all `fill`.
fn with_state(
    fill: u32,
    depth: Depth,
    clocks: SleepClocks,
    check: impl FnOnce(&pac::pmu::PmuSleepState<oer_portable_machine_mmio::Host<'_>>),
) {
    let mut words = memory(fill);
    let mut state = SleepState::host(&mut words).expect("host memory holds the block");
    state.configure(depth, clocks);
    check(&state.state);
}

#[test]
fn a_sleep_keeps_every_domain_on_its_oscillators_off_and_stalls_the_cpu() {
    // Each value below is written, whatever stood in the word.
    for fill in [0, u32::MAX] {
        with_state(fill, Depth::Deep, SleepClocks::Running, |state| {
            let power = state.read_hp_sleep_dig_power();
            assert_eq!(
                power.hp_sleep_pd_top_pd_en(),
                pac::pmu::dictionaries::PowerDown::Powered
            );
            assert_eq!(
                power.hp_sleep_pd_hp_cpu_pd_en(),
                pac::pmu::dictionaries::PowerDown::Powered
            );
            assert_eq!(
                power.hp_sleep_pd_modem_pwr_pd_en(),
                pac::pmu::dictionaries::PowerDown::Powered
            );
            assert_eq!(
                state.read_hp_sleep_hp_sys_cntl().hp_sleep_dig_cpu_stall(),
                pac::pmu::dictionaries::CpuStall::Stalled
            );
            // Every word read ones before: each named value below is written.
            {
                use pac::{
                    dictionaries::WatchdogPause,
                    pmu::dictionaries::{PadHold, PowerDown},
                };
                for powered in [
                    power.hp_sleep_vdd_spi_pd_en(),
                    power.hp_sleep_pd_hp_alive_pd_en(),
                    power.hp_sleep_pd_modem_top_pd_en(),
                    power.hp_sleep_pd_hp_cnnt_pd_en(),
                    state.read_hp_sleep_bias().hp_sleep_pd_cur(),
                    state.read_lp_sleep_bias().lp_sleep_pd_cur(),
                ] {
                    assert_eq!(powered, PowerDown::Powered);
                }
                let sleep = state.read_hp_sleep_hp_sys_cntl();
                assert_eq!(sleep.hp_sleep_lp_pad_hold_all(), PadHold::Released);
                assert_eq!(sleep.hp_sleep_hp_pad_hold_all(), PadHold::Released);
                assert_eq!(sleep.hp_sleep_dig_pause_wdt(), WatchdogPause::Running);
                assert_eq!(
                    state.read_hp_sleep_hp_ck_power().hp_sleep_i2c_iso_en(),
                    pac::pmu::hp_sleep_hp_ck_power::HpSleepI2cIsoEn::Isolated
                );
            }
            assert!(!state.read_hp_sleep_xtal().hp_sleep_xpd_xtal());
            assert!(!state.read_lp_sleep_xtal().lp_sleep_xpd_xtal());
            let pll = state.read_hp_sleep_hp_ck_power();
            assert!(pll.hp_sleep_i2c_retention());
            for on in [
                pll.hp_sleep_xpd_cpll(),
                pll.hp_sleep_xpd_mpll(),
                pll.hp_sleep_xpd_bbpll(),
                pll.hp_sleep_xpd_cpll_i2c(),
                pll.hp_sleep_xpd_mpll_i2c(),
                pll.hp_sleep_xpd_bbpll_i2c(),
                pll.hp_sleep_xpd_bb_i2c(),
                state.read_lp_sleep_lp_ck_power().lp_sleep_xpd_fosc_clk(),
            ] {
                assert!(!on);
            }
            assert!(state.read_hp_sleep_lp_ck_power().hp_sleep_xpd_fosc_clk());
            assert!(state.read_hp_sleep_sysclk().hp_sleep_sys_clk_slp_sel());
            let harts = state.read_hp_sleep_hp_regulator0();
            let lp = state.read_lp_sleep_lp_regulator0();
            assert_eq!(harts.hp_sleep_hp_regulator_dbias().get(), 1);
            assert_eq!(lp.lp_sleep_lp_regulator_dbias().get(), 12);
            assert_eq!(
                state.read_hp_sleep_icg_hp_func().hp_sleep_dig_icg_func_en(),
                u32::MAX
            );
            assert!(state.read_hp_sleep_sysclk().hp_sleep_icg_sys_clock_en());
        });
    }
}

#[test]
fn gated_clocks_close_every_gate() {
    with_state(u32::MAX, Depth::Deep, SleepClocks::Gated, |state| {
        assert_eq!(
            state.read_hp_sleep_icg_hp_func().hp_sleep_dig_icg_func_en(),
            0
        );
        assert_eq!(
            state.read_hp_sleep_icg_hp_apb().hp_sleep_dig_icg_apb_en(),
            0
        );
        assert!(!state.read_hp_sleep_sysclk().hp_sleep_icg_sys_clock_en());
    });
}

#[test]
fn what_wakes_and_what_rejects_are_written_over_what_stood_there() {
    let mut words = memory(u32::MAX);
    let mut control = SleepControl::host(&mut words).expect("host memory holds the block");
    control.select_wake(WakeBy::Nothing);
    control.disable_reject();
    let (sources, rejects) = (
        control.control.read_slp_wakeup_cntl2().wakeup_ena(),
        control.control.read_slp_wakeup_cntl0().slp_reject_en(),
    );
    assert_eq!((sources, rejects), (PmuWakeSources::EMPTY, false));
    // Both statuses stand in the one word that the outcome is read from.
    assert_eq!(control.outcome(), RawOutcome::WokeAndRejected);
}
