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
use oer_chips_esp32s31_hal::{
    peripherals::timg0_alarm::Timg0AlarmInterrupt,
    system::platform::interrupt_controller::facts::LINES,
};
use oer_chips_esp32s31_pac::Interrupt;
use oer_chips_family_platform_interrupt_table::{Class, Entry};
use oer_portable_mmio::InterruptSource;

pub fn on_timer(_: &mut Timg0AlarmInterrupt) {}

// A test composition only: no production handler, cells, actor or vectors.
// The alarm's IRQ owner as its readers bind it: a `Hardware` entry, above the
// level task it pends.
oer_chips_family_platform_interrupt_table::interrupt_table! {
    lines: LINES,
    handler_attributes: [];
    contexts { radio_irq: 3; }
    timer: TimerEntry = Timg0AlarmInterrupt => on_timer, line 18, context radio_irq, hart 0, Hardware;
}

#[test]
fn the_alarm_part_binds_timergrp0_t0_as_a_hardware_entry() {
    assert_eq!(
        <Timg0AlarmInterrupt as InterruptSource>::SOURCE,
        Interrupt::TIMERGRP0_T0.source()
    );
    assert_eq!(TimerEntry::LEVEL, 3);
    let timer = INTERRUPT_TABLE
        .iter()
        .find(|entry| entry.source == <Timg0AlarmInterrupt as InterruptSource>::SOURCE)
        .expect("table includes the timer");
    assert_eq!(timer.class, Class::Hardware);
}
