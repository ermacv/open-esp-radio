//! What the family's sequences keep of the CPU clock: the failure the
//! bootstrap reports when a chip's CPU clock driver does not reach what it
//! was given.
//!
//! The CPU clock's set-up is each chip's driver's (on the S31,
//! `oer-soc-espressif-esp32s31-drivers-cpu-clock`), which maps its own failure into
//! [`BootFailure`](crate::BootFailure).

use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;
/// Why the CPU clock did not reach what it was given.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockFailure {
    /// The root or the dividers read back otherwise after the update.
    Readback,
}

impl ClockFailure {
    /// The `reason=` word of the failure line.
    pub fn reason(self) -> Text {
        match self {
            Self::Readback => text!("clock-readback"),
        }
    }
}
