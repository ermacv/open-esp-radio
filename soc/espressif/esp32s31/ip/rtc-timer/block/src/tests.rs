//! The timer's words over host memory.

use std::{vec, vec::Vec};

use oer_soc_espressif_esp32s31_pac::instances;

use super::{Count, WakeTimer};

/// The timer's words, each `fill`.
fn memory(fill: u32) -> Vec<u32> {
    vec![fill; instances::rtc_timer::SIZE.div_ceil(4)]
}

#[test]
fn a_counter_reading_joins_the_high_and_low_words() {
    // Every timer word reads 0x0102: the high word's 16-bit field and the
    // low word's 32-bit field both hold it.
    let mut words = memory(0x0102);
    let mut timer = WakeTimer::host(&mut words).expect("host memory holds the block");
    timer.capture();
    assert_eq!(timer.captured(), Count::new(0x0102_0000_0102));
}

#[test]
fn the_target_splits_into_the_timer_words() {
    let mut words = memory(0);
    let mut timer = WakeTimer::host(&mut words).expect("host memory holds the block");
    timer.arm(Count::new(0x0001_2345_6789));
    assert_eq!(timer.timer.read_tar0_high().main_timer_tar_high0(), 0x0001);
    assert_eq!(
        timer.timer.read_tar0_low().main_timer_tar_low0(),
        0x2345_6789
    );
}
