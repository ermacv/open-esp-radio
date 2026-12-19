//! The family's measurement on the counter's atoms over host memory from each instance's base: the words
//! hold a pattern, which host memory never changes, so each test sees one
//! way a count ends, and reads the words it left through typed views.

use std::{vec, vec::Vec};

use oer_chips_esp32s31_pac::{
    hp_sys_clkrst::{HpSysClkrstTimg0Calibration, timergrp0_tgrt_ctrl0::RegTimergrp0TgrtClkSrcSel},
    timg::Timg0Calibration,
};
use oer_chips_family_boot::{
    BootFailure, SlowClockFailure, WaitFailure,
    drivers::slow_clock::{Profile, measure},
    slow_clock::{Hertz, SlowClockRate},
    wait::{BootBudget, BootDeadline, BootWait},
};
use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;

use super::{RC_SLOW_CYCLES, SlowClockCalibration};

/// Virtual time that moves a microsecond at every read.
struct Ticking<'a>(&'a VirtualClock);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        self.0
            .advance(Duration::from_micros(1))
            .expect("the test's virtual time does not overflow")
    }
}

/// The family's measurement with the bounds of the S31 bootstrap's
/// profile.
fn profile() -> Profile {
    Profile {
        crystal: Hertz::new(40_000_000).expect("the crystal's rate"),
        end_periodic: BootWait::new("rc-slow-end-periodic", Duration::from_millis(1))
            .expect("a bound"),
        count: BootWait::new("rc-slow-count", Duration::from_millis(27)).expect("a bound"),
    }
}

fn budget() -> BootBudget {
    BootBudget::below(Duration::from_secs(1), Duration::from_secs(9)).expect("below")
}

struct Words {
    timg0: Vec<u32>,
    clkrst: Vec<u32>,
}

impl Words {
    fn filled(timg0: u32) -> Self {
        Self {
            timg0: vec![timg0; 0x100],
            clkrst: vec![0; 0x100],
        }
    }

    fn measure(&mut self) -> Result<SlowClockRate, BootFailure> {
        let clock = VirtualClock::new();
        let ticking = Ticking(&clock);
        let deadline = BootDeadline::start(&ticking, budget());
        measure(&mut self.owner(), &profile(), &deadline)
    }

    fn owner(
        &mut self,
    ) -> SlowClockCalibration<oer_portable_mmio::Host<'_>, oer_portable_mmio::Host<'_>> {
        SlowClockCalibration::host(&mut self.timg0, &mut self.clkrst).expect("the words")
    }

    /// The counter left stopped, RC_SLOW selected undivided, over the
    /// measurement's cycles and threshold.
    fn assert_left_stopped(&mut self) {
        let calibration = Timg0Calibration::host(&mut self.timg0).expect("the words");
        let config = calibration.read_rtccalicfg();
        assert!(!config.rtc_cali_start());
        assert!(!config.rtc_cali_start_cycling());
        assert_eq!(config.rtc_cali_max(), RC_SLOW_CYCLES);
        assert_eq!(
            calibration
                .read_rtccalicfg2()
                .rtc_cali_timeout_thres()
                .get(),
            1024 << 10
        );
        let clock = HpSysClkrstTimg0Calibration::host(&mut self.clkrst).expect("the words");
        let word = clock.read_timergrp0_tgrt_ctrl0();
        assert_eq!(
            word.reg_timergrp0_tgrt_clk_src_sel_variant(),
            Some(RegTimergrp0TgrtClkSrcSel::RcSlow)
        );
        assert_eq!(word.reg_timergrp0_tgrt_clk_div_num(), 0);
    }
}

#[test]
fn a_ready_count_is_the_rate_of_the_crystal_cycles_it_counted() {
    // Every bit set: a periodic calculation runs and reads ended, and the
    // count reads ready with every value bit set.
    let mut words = Words::filled(u32::MAX);
    let rate = words.measure().expect("a rate");
    let counted = Timg0Calibration::host(&mut words.timg0)
        .expect("the words")
        .read_rtccalicfg1()
        .rtc_cali_value()
        .get();
    assert_eq!(rate.crystal_cycles(), counted);
    assert_eq!(rate.slow_cycles(), 1024);
    assert_eq!(
        rate.rate(),
        Hertz::new((40_000_000_u64 * 1024 / u64::from(counted)) as u32)
    );
    words.assert_left_stopped();
}

#[test]
fn the_counter_s_own_timeout_is_refused_after_the_counter_stops() {
    // Only bit 0: no periodic calculation, never ready, timed out.
    let mut words = Words::filled(1);
    assert_eq!(
        words.measure(),
        Err(BootFailure::SlowClock(SlowClockFailure::Timeout))
    );
    words.assert_left_stopped();
}

#[test]
fn a_count_that_never_ends_passes_its_named_bound_after_the_counter_stops() {
    let mut words = Words::filled(0);
    assert_eq!(
        words.measure(),
        Err(BootFailure::Wait(WaitFailure::TimedOut("rc-slow-count")))
    );
    words.assert_left_stopped();
}

#[test]
fn a_periodic_calculation_that_never_ends_is_refused_before_the_count() {
    // Bit 12 alone: a periodic calculation runs and never ends.
    let mut words = Words::filled(1 << 12);
    assert_eq!(
        words.measure(),
        Err(BootFailure::Wait(WaitFailure::TimedOut(
            "rc-slow-end-periodic"
        )))
    );
    // Nothing of the count was set up: the clock word is as found.
    let clock = HpSysClkrstTimg0Calibration::host(&mut words.clkrst).expect("the words");
    assert_eq!(
        clock
            .read_timergrp0_tgrt_ctrl0()
            .reg_timergrp0_tgrt_clk_src_sel_variant(),
        None
    );
}
