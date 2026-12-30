#![cfg_attr(
    target_arch = "riscv32",
    expect(
        clippy::cast_possible_truncation,
        reason = "the CPU exception path as one module"
    )
)]
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
//! The ESP32-S31 side of an image's platform over the Espressif staged
//! runtime (`oer-soc-espressif-family-platform-runtime`) and executor
//! (`oer-soc-espressif-family-platform-executor`), whose fatal paths and owned blocks are the
//! HAL's port ([`oer_soc_espressif_esp32s31_hal::system::platform::Port`]).
//!
//! - `Esp32s31`: the executor's chip binding (chip target only), whose statics `bind!`
//!   declares here once: the storage of the port's owned blocks, the one
//!   waker vtable. Images name it in every executor type
//!   (`Executor<Esp32s31, 0>`).
//!
//! It also holds what the chip adds to the runtime's fault records, which needs both the
//! HAL's types and the runtime's records, so neither of them can hold it:
//!
//! - [`exception`]: what the port read of the interrupt blocks after a trap, as the next boot
//!   reports it beside the runtime's trap-time frame.
//!
//! [`level_alarm`] is TIMG0 T0 as a level task's alarm.
//!
//! [`sampler`] is the program-counter sampler on TIMG1 T0 an image may
//! select, reporting through its observer.
//!
//! `host_link` serves a program's host over its USB console.
//!
//! [`addresses`] are the station's and the access point's, made of the eFuse's.
//!
//! `start` is a program's start: what its `main` is given, and the steps it writes.
//!
//! [`secondary`] is hart 1: its bring-up by the image's start, and the runs a program
//! lends it.

#[cfg(all(target_arch = "riscv32", oer_cpu_load))]
pub mod account;
pub mod addresses;
#[cfg(target_arch = "riscv32")]
pub mod ahead;
/// The brownout detector, which a program has on from its start: its switch off and on again.
pub mod brownout {
    pub use oer_soc_espressif_esp32s31_drivers_brownout::{
        BrownoutDetector, BrownoutOn, Found, OFF, SETTINGS, off, on,
    };
}
pub mod crypto;
pub mod exception;
#[cfg(target_arch = "riscv32")]
pub mod level_alarm;

/// The ESP32-S31's executor binding over the HAL's platform port; the
/// executor runs on the chip target only.
#[cfg(target_arch = "riscv32")]
pub struct Esp32s31 {
    _private: (),
}
#[cfg(target_arch = "riscv32")]
oer_soc_espressif_family_platform_executor::bind!(
    Esp32s31,
    oer_soc_espressif_esp32s31_hal::system::platform::Port,
    level pend oer_soc_espressif_esp32s31_hal::system::platform::TaskPend
);

#[cfg(target_arch = "riscv32")]
impl oer_soc_espressif_family_platform_runtime::adoption::Binding for Esp32s31 {
    type Platform = oer_soc_espressif_esp32s31_hal::system::platform::Port;
    type Early<'h> = early::Booting<'h>;
    type Driver = oer_soc_espressif_esp32s31_hal::system::root::RuntimePort;
    /// The devices, the right to the tokens of the program's table, what hart 1 is
    /// brought up with, and the memory the program runs from.
    type Hardware = (
        oer_soc_espressif_esp32s31_hal::system::root::Hardware,
        oer_portable_memory_placement::Right<oer_soc_espressif_family_interrupt_table::TableRight>,
        oer_soc_espressif_esp32s31_hal::system::root::Hart1Parts,
        oer_soc_espressif_esp32s31_hal::system::root::ProgramMemory,
    );
    type Interrupts = oer_soc_espressif_esp32s31_hal::system::platform::Hart0Grant;
    type Controller = oer_soc_espressif_esp32s31_hal::system::platform::InterruptController;

    fn split(
        parts: oer_soc_espressif_esp32s31_hal::system::root::PlatformParts,
    ) -> (Self::Hardware, Self::Interrupts) {
        (
            (parts.hardware, parts.table, parts.hart1, parts.psram),
            parts.interrupts.grant,
        )
    }

    fn early((hardware, ..): &mut Self::Hardware) -> Self::Early<'_> {
        early::Booting::of(hardware)
    }

    fn controller(
        interrupts: Self::Interrupts,
        hart: oer_portable_machine_riscv::OnHart<0>,
    ) -> Self::Controller {
        interrupts.into_controller(hart)
    }

    fn report_beside(
        early: &mut Self::Early<'_>,
        exception: &oer_soc_espressif_family_platform_runtime::trap::PreviousException,
        read: &[u8],
    ) -> Result<(), oer_soc_espressif_family_platform_runtime::adoption::Refused> {
        exception::report_beside(early, exception, read)
    }
}

/// The slow clock's period for the MAC's cold start, by its rate as the bootstrap of this start
/// measured it.
///
/// # Errors
/// The bootstrap left no rate, or one whose period the MAC's word does not hold.
#[cfg(target_arch = "riscv32")]
pub fn slow_clock_period() -> Result<
    oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod,
    oer_soc_espressif_family_boot::adoption::NoSlowClock,
> {
    oer_soc_espressif_family_platform_runtime::starts::slow_clock()
        .and_then(oer_soc_espressif_esp32s31_hal::types::SlowClockPeriod::of)
        .ok_or(oer_soc_espressif_family_boot::adoption::NoSlowClock)
}

/// The runtime's arming by the watchdogs' driver, in the adoption's order:
/// each group opened, its watchdog stopped and the group shut, then the RTC watchdog armed, in the
/// stages of `hang`, counted on the slow clock as the bootstrap measured it.
///
/// # Errors
/// The bootstrap left no rate, or one the hold's word cannot carry: nothing is written.
#[cfg(target_arch = "riscv32")]
pub fn arm_watchdogs(
    parts: oer_soc_espressif_esp32s31_hal::system::root::WatchdogParts,
    hang: oer_soc_espressif_esp32s31_drivers_watchdog::HangReset,
) -> Result<
    oer_soc_espressif_esp32s31_hal::system::root::Armed,
    oer_soc_espressif_family_boot::adoption::NoSlowClock,
> {
    let holds = oer_soc_espressif_family_platform_runtime::starts::slow_clock()
        .and_then(oer_soc_espressif_esp32s31_drivers_watchdog::Holds::at)
        .ok_or(oer_soc_espressif_family_boot::adoption::NoSlowClock)?;
    let oer_soc_espressif_esp32s31_hal::system::root::WatchdogParts {
        mut main0,
        mut main1,
        mut group0,
        group1,
        rtc,
        super_watchdog,
    } = parts;
    let (group1, rtc) = oer_soc_espressif_esp32s31_drivers_watchdog::arm_runtime(
        &mut group0,
        group1,
        &mut main0,
        &mut main1,
        rtc,
        holds,
        hang,
    );
    Ok(oer_soc_espressif_esp32s31_hal::system::root::Armed {
        watchdogs: oer_soc_espressif_esp32s31_hal::system::root::Watchdogs {
            main0,
            main1,
            rtc,
            super_watchdog,
        },
        group0,
        group1,
    })
}

pub mod reset_causes;
pub mod sampler;
pub mod secondary;
pub mod stood;

#[cfg(target_arch = "riscv32")]
pub mod platform;

#[cfg(target_arch = "riscv32")]
pub mod console;
#[cfg(target_arch = "riscv32")]
pub mod early;
#[cfg(target_arch = "riscv32")]
pub mod host_link;
#[cfg(target_arch = "riscv32")]
pub mod start;
