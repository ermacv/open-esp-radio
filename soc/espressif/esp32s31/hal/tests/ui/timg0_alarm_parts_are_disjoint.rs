#![no_std]
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::peripherals::timg0_alarm::{
    AlarmDelay, Timg0AlarmInterrupt, Timg0AlarmProgram,
};

const SOON: AlarmDelay = AlarmDelay::clamped(Duration::from_micros(1));

pub fn armed_while_it_is_on(program: &mut Timg0AlarmProgram) {
    #[cfg(ui_reject)]
    program.arm_after(SOON); // ui-error: E0599
    #[cfg(not(ui_reject))]
    program.on().arm_after(SOON);
}

pub fn interrupt_only(interrupt: &mut Timg0AlarmInterrupt) {
    #[cfg(ui_reject)]
    let _ = interrupt.on(); // ui-error: E0599
    #[cfg(not(ui_reject))]
    let _ = interrupt.acknowledge();
}

pub fn on_once(program: &mut Timg0AlarmProgram) {
    let first = program.on();
    #[cfg(ui_reject)]
    let _second = program.on(); // ui-error: E0499
    drop(first);
}
