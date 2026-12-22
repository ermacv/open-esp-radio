#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
use oer_portable_machine_mmio::InterruptSource;
use oer_soc_espressif_esp32s31_hal::peripherals::{
    timg0_alarm::Timg0AlarmInterrupt, timg1_alarm::Timg1AlarmInterrupt,
};
use oer_soc_espressif_esp32s31_pac::Interrupt;

#[test]
fn the_group_one_alarm_part_serves_its_own_timer0_source() {
    assert_eq!(
        <Timg1AlarmInterrupt as InterruptSource>::SOURCE,
        Interrupt::TIMERGRP1_T0.source()
    );
    assert_ne!(
        <Timg1AlarmInterrupt as InterruptSource>::SOURCE,
        <Timg0AlarmInterrupt as InterruptSource>::SOURCE
    );
}
