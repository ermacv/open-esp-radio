//! What the family's sequences keep of the CPU clock: the failure the
//! bootstrap reports when a chip's CPU clock driver does not reach what it
//! was given, and the PLLs' active-state power the PSRAM start keeps.
//!
//! The CPU clock's set-up is each chip's driver's (on the S31,
//! `oer-chips-esp32s31-drivers-cpu-clock`), which maps its own failure into
//! [`BootFailure`](crate::BootFailure).

use crate::Access;

/// The PLLs' power in the PMU's active state, which the PMU applies again on
/// every state change: a PLL the boot powers only by the immediate ties
/// would stop at the first one. The words belong to another block than the
/// clock's, so the sequences take them as a separate owner.
pub trait ActivePllPower {
    /// Keep the external memory's PLL powered in the active state.
    fn keep_memory_pll(&mut self, access: Access<'_>);
}

/// Why the CPU clock did not reach what it was given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockFailure {
    /// The root or the dividers read back otherwise after the update.
    Readback,
}

impl ClockFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Readback => "clock-readback",
        }
    }
}
