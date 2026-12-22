#![no_std]
use oer_soc_espressif_esp32s31_hal::peripherals::{system_timer::SystimerAlarm0, timg0_alarm::{AlarmDelay, Timg0AlarmProgram, Timg0AlarmInterrupt}};
use oer_soc_espressif_family_platform_interrupt_table::Silent;
use oer_portable_values_time::Duration;

pub fn arm(
    timer: &mut Timg0AlarmProgram,
    _own: &Silent<Timg0AlarmInterrupt>,
    _other: &Silent<SystimerAlarm0>,
) {
    #[cfg(ui_reject)]
    timer.arm_after(AlarmDelay::clamped(Duration::from_micros(40)), _other); // ui-error: E0277
    #[cfg(not(ui_reject))]
    timer.arm_after(AlarmDelay::clamped(Duration::from_micros(40)), _own);
}
