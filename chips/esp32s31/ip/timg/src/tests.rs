//! The counter's atoms on host memory: each one's stores and reads.

use std::{vec, vec::Vec};

use oer_chips_esp32s31_pac::timg::Timg0Calibration;
use oer_portable_bounded::bits::U32;

use super::{Count, FrequencyCounter, Mode};

/// Timer group zero's words, each filled with `fill`.
fn words(fill: u32) -> Vec<u32> {
    vec![fill; oer_chips_esp32s31_pac::instances::timg0::SIZE / 4]
}

fn counter(words: &mut [u32]) -> FrequencyCounter<oer_portable_mmio::Host<'_>> {
    FrequencyCounter::new(Timg0Calibration::host(words).expect("the words"))
}

#[test]
fn the_mode_is_the_start_cycling_bit_as_found() {
    let mut set = words(u32::MAX);
    assert_eq!(counter(&mut set).mode(), Mode::Periodic);
    let mut clear = words(0);
    assert_eq!(counter(&mut clear).mode(), Mode::OneShot);
}

#[test]
fn the_end_of_a_periodic_calculation_lowers_the_timeout_to_one() {
    let mut words = words(0);
    counter(&mut words).end_periodic();
    let calibration = Timg0Calibration::host(&mut words).expect("the words");
    assert_eq!(
        calibration
            .read_rtccalicfg2()
            .rtc_cali_timeout_thres()
            .get(),
        1
    );
}

#[test]
fn a_start_sets_its_cycles_and_timeout_and_its_end_clears_the_start() {
    let mut words = words(u32::MAX);
    {
        let mut counter = counter(&mut words);
        let counting = counter.start(U32::constant::<1024>(), U32::constant::<{ 1024 << 10 }>());
        drop(counting);
    }
    let calibration = Timg0Calibration::host(&mut words).expect("the words");
    let config = calibration.read_rtccalicfg();
    assert!(!config.rtc_cali_start_cycling());
    assert!(!config.rtc_cali_start());
    assert_eq!(config.rtc_cali_max().get(), 1024);
    assert_eq!(
        calibration
            .read_rtccalicfg2()
            .rtc_cali_timeout_thres()
            .get(),
        1024 << 10
    );
}

#[test]
fn a_running_count_leaves_the_start_set() {
    let mut words = words(0);
    let mut counter = counter(&mut words);
    let counting = counter.start(U32::constant::<1024>(), U32::constant::<{ 1024 << 10 }>());
    assert_eq!(counting.count(), Count::Running);
    drop(counting);
    drop(counter);
    // The start cleared by the count's end: its rising edge is gone.
    let calibration = Timg0Calibration::host(&mut words).expect("the words");
    assert!(!calibration.read_rtccalicfg().rtc_cali_start());
}

#[test]
fn a_sample_answers_ready_before_the_timeout() {
    // Every bit set: ready and timed out both; ready wins with the value.
    let mut all = words(u32::MAX);
    let Count::Ready(value) = counter(&mut all).count() else {
        panic!("ready");
    };
    assert_eq!(value, U32::<25>::constant::<{ (1 << 25) - 1 }>());
    // Bit 0 alone: not ready, and the timeout's flag set.
    let mut timed_out = words(1);
    assert_eq!(counter(&mut timed_out).count(), Count::TimedOut);
    let mut none = words(0);
    assert_eq!(counter(&mut none).count(), Count::Running);
}
