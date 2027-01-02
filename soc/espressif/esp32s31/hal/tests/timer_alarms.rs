use oer_portable_machine_mmio::InterruptSource;
use oer_soc_espressif_esp32s31_hal::peripherals::timer_group::{AlarmInterrupt, Group0, Group1};
use oer_soc_espressif_esp32s31_pac::Interrupt;
use oer_soc_espressif_esp32s31_platform::{LineEnable, interrupt_controller::facts::LINES};
use oer_soc_espressif_family_interrupt_table::{Class, Entry, Leaves};

pub fn on_timer(_: &mut AlarmInterrupt<Group0>) -> Leaves {
    Leaves::Over
}

// A test composition only: no production handler, cells, actor or vectors.
// The alarm's IRQ owner as its readers bind it: a `Hardware` entry, above the
// level task it pends.
oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: LINES,
    handler_attributes: [];
    byte: [LineEnable];
    contexts { radio_irq: 3; }
    timer: TimerEntry = AlarmInterrupt<Group0> => on_timer, line 18, context radio_irq, hart 0, Hardware;
}

#[test]
fn the_alarm_part_binds_timergrp0_t0_as_a_hardware_entry() {
    assert_eq!(
        <AlarmInterrupt<Group0> as InterruptSource>::SOURCE,
        Interrupt::TIMERGRP0_T0.source()
    );
    assert_eq!(TimerEntry::LEVEL, 3);
    let timer = INTERRUPT_TABLE
        .iter()
        .find(|entry| entry.source == <AlarmInterrupt<Group0> as InterruptSource>::SOURCE)
        .expect("table includes the timer");
    assert_eq!(timer.class, Class::Hardware);
}

#[test]
fn each_group_s_alarm_part_serves_its_own_timer_0() {
    assert_eq!(
        <AlarmInterrupt<Group1> as InterruptSource>::SOURCE,
        Interrupt::TIMERGRP1_T0.source()
    );
    assert_ne!(
        <AlarmInterrupt<Group1> as InterruptSource>::SOURCE,
        <AlarmInterrupt<Group0> as InterruptSource>::SOURCE
    );
}
