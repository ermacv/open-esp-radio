#![expect(
    clippy::fn_params_excessive_bools,
    reason = "the CPU exception path as one module"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "the CPU exception path as one module"
)]
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
//! The ESP32-S31 side of an image's platform over the Espressif staged
//! runtime (`oer-soc-espressif-family-platform-runtime`) and executor
//! (`oer-soc-espressif-family-platform-executor`), whose fatal paths and owned blocks are the
//! HAL's port ([`oer_soc_espressif_esp32s31_hal::system::platform::Port`]).
//!
//! - `Esp32s31`: the executor's chip binding (chip target only), whose statics `bind!`
//!   declares here once: the storage of the port's owned blocks, the one
//!   waker vtable. Images name it in every executor type
//!   (`Executor<Esp32s31, 0>`) and declare their Embassy time driver.
//!
//! It also holds the chip's retained fault records, which need both the
//! HAL's types and the runtime's retained memory and fatal path, so neither
//! of them can hold them:
//!
//! - [`diagnostic_text`]: a variant path as a record's text, which those
//!   records and the image's boot-failure reasons share;
//! - [`exception`]: the exception hook every image passes to `entry!`,
//!   which retains what the interrupt controller showed after the trap
//!   beside the runtime's trap-time frame, and the next boot's report.
//!
//! [`level_alarm`] is TIMG0 T0 as a level task's alarm.
//!
//! [`sampler`] is the program-counter sampler on TIMG1 T0 an image may
//! select, reporting through its observer.
//!
//! [`secondary`] launches hart 1 during boot, under its own deadline over the
//! system timer, before the image starts its executor, and hands it its
//! interrupt grant and the image's parts for it.

pub mod crypto;
pub mod diagnostic_text;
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
    level pend oer_soc_espressif_esp32s31_hal::system::platform::TaskPend<0>
);

#[cfg(target_arch = "riscv32")]
impl oer_soc_espressif_family_platform_runtime::adoption::Binding for Esp32s31 {
    type Platform = oer_soc_espressif_esp32s31_hal::system::platform::Port;
    type Driver = oer_soc_espressif_esp32s31_hal::system::root::RuntimePort;
    type Hardware = oer_soc_espressif_esp32s31_hal::system::root::Hardware;
    type Interrupts = oer_soc_espressif_esp32s31_hal::system::platform::Hart0Grant;
    type Controller = oer_soc_espressif_esp32s31_hal::system::platform::InterruptController;

    /// The runtime's arming by the watchdogs' driver, in the adoption's
    /// order: the groups' clocks, both stops, then the RTC watchdog armed.
    fn arm_watchdogs(
        parts: oer_soc_espressif_esp32s31_hal::system::root::WatchdogParts,
    ) -> oer_soc_espressif_esp32s31_hal::system::root::Watchdogs {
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
        );
        oer_soc_espressif_esp32s31_hal::system::root::Watchdogs {
            main0,
            main1,
            group0,
            group1,
            rtc,
            super_watchdog,
        }
    }

    fn split(
        parts: oer_soc_espressif_esp32s31_hal::system::root::PlatformParts,
    ) -> (Self::Hardware, Self::Interrupts) {
        (parts.hardware, parts.interrupts.grant)
    }

    fn controller(
        interrupts: Self::Interrupts,
    ) -> Result<Self::Controller, oer_soc_espressif_family_platform_port::ForeignHart> {
        interrupts.into_controller()
    }
}

pub mod reset_causes;
pub mod sampler;
pub mod secondary;

#[cfg(target_arch = "riscv32")]
pub mod platform;

#[cfg(target_arch = "riscv32")]
pub mod console;
