//! The sleep owner over host memory, driven through the family sequence:
//! what a sleep leaves in the words, read back through the same owner.

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::{dictionaries::PmuWakeSources, instances};
use oer_soc_espressif_family_drivers_pmu::sleep::{
    Count, Outcome, SleepClocks, SleepError, SleepRequest, now, sleep_until,
};

use super::{
    Depth, Domains, Forces, MIN_SLEEP, RawStatus, Sleep, SleepRegisters, SlowWaits, State, Words,
};
use oer_portable_values_counter::Hertz;

type HostSleep<'a> = Sleep<
    oer_portable_machine_mmio::Host<'a>,
    oer_portable_machine_mmio::Host<'a>,
    oer_portable_machine_mmio::Host<'a>,
>;

/// The fastest slow clock of the three boards that were measured.
///
/// SOURCE: HW_S31_RC_SLOW_THREE_BOARDS_20261225.
const FASTEST: Hertz = Hertz::constant::<152_911>();

/// The depth whose words the tests read.
const DEEP: State = State {
    depth: Depth::Deep,
    forces: Forces::Released,
    domains: Domains::Powered,
    modem: Words::AsVendor,
    retention: Words::AsVendor,
};

/// Host memory of `bytes` bytes, each word `fill`.
fn memory(bytes: usize, fill: u32) -> Vec<u32> {
    vec![fill; bytes.div_ceil(4)]
}

/// Run `check` on a sleep owner whose sleep-state words start at zero,
/// whose control words all read `control_fill` and whose LP timer words all
/// read `timer_fill`.
fn with_owner(control_fill: u32, timer_fill: u32, check: impl FnOnce(&mut HostSleep<'_>)) {
    let mut state = memory(instances::pmu::SIZE, 0);
    let mut control = memory(instances::pmu::SIZE, control_fill);
    let mut timer = memory(instances::rtc_timer::SIZE, timer_fill);
    let mut owner = SleepRegisters::host(&mut state, &mut control, &mut timer)
        .expect("host memory holds the blocks")
        .with_waits(SlowWaits::at(FASTEST).expect("every wait fits"), DEEP);
    check(&mut owner);
}

fn request(clocks: SleepClocks) -> SleepRequest {
    SleepRequest {
        wake_at: Count::new(0x0001_2345_6789),
        give_up_after: Count::new(0x0001_2345_9999),
        clocks,
    }
}

#[test]
fn a_counter_reading_joins_the_high_and_low_words() {
    // Every timer word reads 0x0102: the high word's 16-bit field and the
    // low word's 32-bit field both hold it.
    with_owner(0, 0x0102, |owner| {
        assert_eq!(now(owner), Count::new(0x0102_0000_0102));
    });
}

#[test]
fn a_sleep_keeps_every_domain_on_its_oscillators_off_and_stalls_the_cpu() {
    // Every control word reads ones: the raw status reports a reject at
    // once, so the sequence runs to its end.
    with_owner(u32::MAX, 0, |owner| {
        let slept = sleep_until(owner, request(SleepClocks::Running)).expect("an outcome");
        assert!(matches!(slept.outcome, Outcome::Rejected { .. }));
        let state = &owner.registers.state;
        let power = state.read_hp_sleep_dig_power();
        assert_eq!(
            power.hp_sleep_pd_top_pd_en(),
            oer_soc_espressif_esp32s31_pac::pmu::dictionaries::PowerDown::Powered
        );
        assert_eq!(
            power.hp_sleep_pd_hp_cpu_pd_en(),
            oer_soc_espressif_esp32s31_pac::pmu::dictionaries::PowerDown::Powered
        );
        assert_eq!(
            power.hp_sleep_pd_modem_pwr_pd_en(),
            oer_soc_espressif_esp32s31_pac::pmu::dictionaries::PowerDown::Powered
        );
        assert_eq!(
            state.read_hp_sleep_hp_sys_cntl().hp_sleep_dig_cpu_stall(),
            oer_soc_espressif_esp32s31_pac::pmu::dictionaries::CpuStall::Stalled
        );
        // Every word read ones before: each named value below is written.
        {
            use oer_soc_espressif_esp32s31_pac::{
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
                oer_soc_espressif_esp32s31_pac::pmu::hp_sleep_hp_ck_power::HpSleepI2cIsoEn::Isolated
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

#[test]
fn a_record_reads_what_the_last_request_left_without_acknowledging() {
    // Every control and timer word reads ones.
    with_owner(u32::MAX, u32::MAX, |owner| {
        let record = owner.registers.record();
        assert_eq!(
            (record.woke, record.rejected, record.target_fired),
            (RawStatus::Raised, RawStatus::Raised, RawStatus::Raised)
        );
        assert_eq!(
            record.wake_causes.0,
            owner
                .registers
                .control
                .read_slp_wakeup_status0()
                .wakeup_cause()
        );
        assert_eq!(record.rtc, Count::new(0xffff_ffff_ffff));
        assert!(
            owner.registers.control.read_int_raw().soc_wakeup_int_raw(),
            "nothing acknowledged"
        );
    });
}

#[test]
fn gated_clocks_close_every_gate() {
    with_owner(u32::MAX, 0, |owner| {
        sleep_until(owner, request(SleepClocks::Gated)).expect("an outcome");
        let state = &owner.registers.state;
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
fn the_target_splits_into_the_timer_words_and_the_wake_ends_disabled() {
    with_owner(u32::MAX, 0, |owner| {
        sleep_until(owner, request(SleepClocks::Running)).expect("an outcome");
        assert_eq!(
            owner
                .registers
                .timer
                .read_tar0_high()
                .main_timer_tar_high0(),
            0x0001
        );
        assert_eq!(
            owner.registers.timer.read_tar0_low().main_timer_tar_low0(),
            0x2345_6789
        );
        assert_eq!(
            owner.registers.control.read_slp_wakeup_cntl2().wakeup_ena(),
            PmuWakeSources::EMPTY
        );
        assert!(
            !owner
                .registers
                .control
                .read_slp_wakeup_cntl0()
                .slp_reject_en()
        );
    });
}

/// The entry takes its own time beside the minimum sleep: a target behind one minimum alone is
/// refused, and nothing is written.
#[test]
fn a_target_within_twice_the_minimum_sleep_is_too_soon() {
    // The words answer an outcome at once, so a request that is made ends too.
    with_owner(u32::MAX, 0, |owner| {
        // The timer stands at 0; the minimum is 69 counts at this rate.
        let refused = sleep_until(
            owner,
            SleepRequest {
                wake_at: Count::new(138),
                give_up_after: Count::new(1_000),
                clocks: SleepClocks::Running,
            },
        );
        assert!(matches!(refused, Err(SleepError::TooSoon { .. })));
        let clocks = owner.registers.state.read_hp_sleep_lp_ck_power();
        assert!(!clocks.hp_sleep_xpd_fosc_clk());
    });
}

/// The words count the clock that runs, so a wait is never shorter than it is told: at the
/// nominal 136 kHz the fastest board's 450 us were 403.
#[test]
fn the_slow_waits_last_as_long_as_they_are_told_at_the_measured_rate() {
    with_owner(u32::MAX, 0, |owner| {
        sleep_until(owner, request(SleepClocks::Running)).expect("an outcome");
        let word = owner.registers.control.read_slp_wakeup_cntl3();
        let counts = u64::from(word.hp_min_slp_val());
        assert_eq!(word.lp_min_slp_val(), word.hp_min_slp_val());
        assert!(counts * 1_000_000 >= MIN_SLEEP.as_micros() * u64::from(FASTEST.get()));
        assert!((counts - 1) * 1_000_000 < MIN_SLEEP.as_micros() * u64::from(FASTEST.get()));
    });
    assert_eq!(SlowWaits::at(Hertz::constant::<600_000>()), None);
}
