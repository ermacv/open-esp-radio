#![expect(clippy::fn_params_excessive_bools, reason = "each block as a unit")]
#![expect(clippy::cast_possible_truncation, reason = "each block as a unit")]
//! Espressif bootstrap sequences over a chip's typed register traits.
//!
//! Before an executor exists there is nothing to yield to: hardware
//! bring-up polls. Every poll here is a named boot wait ([`wait::BootWait`])
//! with its own bound, and all of them run under one boot deadline
//! ([`wait::BootDeadline`]) whose budget lies below the RTC watchdog the
//! bootloader left armed ([`wait::BootBudget`]). A wait that passes its bound
//! or the deadline is a typed [`BootFailure`]; no sequence falls back to a
//! value it did not read.
//!
//! The CPU clock, the caches, the flash, the PSRAM and the low-power clocks
//! are brought up by drivers of the chip's own, over its IP blocks; this
//! crate holds what they report to the boot, the waits they poll under and
//! the sequences whose registers a chip HAL still implements as traits.
//!
//! - [`drivers`]: core control, APM and TRNG;
//! - [`clock`]: the CPU clock's failure, a chip driver's to report;
//! - [`cache`]: why a cache operation's range was refused, a chip driver's to
//!   report;
//! - [`mmu`]: a range mapped into free entries of an MMU table's window, each
//!   entry read back;
//! - [`flash`]: the flash's failure and what its take and its tuning found,
//!   a chip driver's to report;
//! - [`psram`]: the PSRAM's failure, a chip driver's to report;
//! - [`voltage`]: what drives the harts' regulator, a chip driver's to report.
#![no_std]
#![forbid(unsafe_code)]

use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;
#[cfg(test)]
extern crate self as oer_soc_espressif_family_boot;
#[cfg(test)]
extern crate std;

pub mod adoption;
pub mod bias;
pub mod boot_clock;
pub mod cache;
pub mod clock;
pub mod drivers;
pub mod flash;
pub mod mmu;
pub mod psram;
pub mod slow_clock;
pub mod voltage;
pub mod wait;

#[cfg(test)]
mod tests;

pub use cache::CacheFailure;
pub use clock::ClockFailure;
pub use flash::FlashFailure;
pub use mmu::MmuFailure;
pub use psram::PsramFailure;
pub use slow_clock::SlowClockFailure;
pub use wait::WaitFailure;

/// Why the boot stopped: the bootstrap reports it and halts; nothing falls
/// back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootFailure {
    /// The latch of the counter that every wait is timed by does not settle.
    CounterLatch,
    /// A named boot wait was refused or passed its bound or the boot deadline.
    Wait(WaitFailure),
    /// The CPU clock did not reach its profile.
    Clock(ClockFailure),
    /// A cache operation's range was refused.
    Cache(CacheFailure),
    /// An MMU entry or range was refused.
    Mmu(MmuFailure),
    /// A flash read or the flash timing was refused.
    Flash(FlashFailure),
    /// Every calibration of the bias reference ended where its search begins.
    BiasReference,
    /// The PSRAM did not come up.
    Psram(PsramFailure),
    /// The slow clock's measurement ended without its rate.
    SlowClock(SlowClockFailure),
    /// A PMA write of the entry's chain did not read back.
    Pma(PmaReadback),
    /// The measured slow clock gives the RTC watchdog's timeout no hold
    /// its word can carry.
    RtcWatchdogHold,
}

/// A PMA CSR write of the entry's chain that read back another value: the
/// write's reported index (the entry, plus 0x100 for its address CSR), the
/// value written and the value read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PmaReadback {
    pub index: u32,
    pub written: u32,
    pub read: u32,
}

impl From<PmaReadback> for BootFailure {
    fn from(failure: PmaReadback) -> Self {
        Self::Pma(failure)
    }
}

impl BootFailure {
    /// The `reason=` word of the bootstrap's failure line.
    pub fn reason(self) -> Text {
        match self {
            Self::CounterLatch => text!("monotonic"),
            Self::Wait(failure) => failure.reason(),
            Self::Clock(failure) => failure.reason(),
            Self::Cache(failure) => failure.reason(),
            Self::Mmu(failure) => failure.reason(),
            Self::Flash(failure) => failure.reason(),
            Self::Psram(failure) => failure.reason(),
            Self::SlowClock(failure) => failure.reason(),
            Self::Pma(_) => text!("pma-readback"),
            Self::BiasReference => text!("bias-reference"),
            Self::RtcWatchdogHold => text!("rtc-watchdog-hold"),
        }
    }

    /// The named boot wait that failed, if the failure is a wait's.
    pub const fn wait(self) -> Option<&'static str> {
        match self {
            Self::Wait(failure) => Some(failure.wait()),
            _ => None,
        }
    }
}

impl From<SlowClockFailure> for BootFailure {
    fn from(failure: SlowClockFailure) -> Self {
        Self::SlowClock(failure)
    }
}

impl From<WaitFailure> for BootFailure {
    fn from(failure: WaitFailure) -> Self {
        Self::Wait(failure)
    }
}

impl From<ClockFailure> for BootFailure {
    fn from(failure: ClockFailure) -> Self {
        Self::Clock(failure)
    }
}

impl From<CacheFailure> for BootFailure {
    fn from(failure: CacheFailure) -> Self {
        Self::Cache(failure)
    }
}

impl From<MmuFailure> for BootFailure {
    fn from(failure: MmuFailure) -> Self {
        Self::Mmu(failure)
    }
}

impl From<FlashFailure> for BootFailure {
    fn from(failure: FlashFailure) -> Self {
        Self::Flash(failure)
    }
}

impl From<PsramFailure> for BootFailure {
    fn from(failure: PsramFailure) -> Self {
        Self::Psram(failure)
    }
}
