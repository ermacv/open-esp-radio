//! What the chip says of its two timer groups' alarms: their instances, and the
//! crystal that drives each group's timer 0. The alarm is the timer group's own
//! (`oer_ip_espressif_timg_block::Alarm`).
//!
//! The clock and its source stand in each group's clock word, which the runtime's start
//! writes once with the watchdogs' (`oer-soc-espressif-esp32s31-drivers-watchdog`). T0 of
//! group zero is a level task's timer, that of group one the profiler's. Nobody has a T1.

use oer_ip_espressif_timg_block::Microseconds;
pub use oer_ip_espressif_timg_block::{Alarm, AlarmInterrupt, AlarmOn, AlarmParts, Target};
use oer_portable_machine_mmio::At;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{TimerGroup0Peripherals, TimerGroup1Peripherals},
};

use oer_soc_espressif_esp32s31_pac::clock_sources::XTAL;

/// Where timer group zero lies.
pub type Group0 = At<instances::Timg0>;
/// Where timer group one lies.
pub type Group1 = At<instances::Timg1>;

const MICROSECONDS: Microseconds = match Microseconds::of(XTAL) {
    Some(microseconds) => microseconds,
    None => panic!("the crystal has a whole number of cycles in a microsecond"),
};

/// Group zero's alarm. This performs no MMIO.
pub(crate) const fn alarm0(parts: TimerGroup0Peripherals) -> AlarmParts<Group0> {
    AlarmParts::new(
        parts.timg0_timer0,
        parts.timg0_interrupt_enable,
        parts.timg0_interrupt_events,
        MICROSECONDS,
    )
}

/// Group one's alarm. This performs no MMIO.
pub(crate) const fn alarm1(parts: TimerGroup1Peripherals) -> AlarmParts<Group1> {
    AlarmParts::new(
        parts.timg1_timer0,
        parts.timg1_interrupt_enable,
        parts.timg1_interrupt_events,
        MICROSECONDS,
    )
}
