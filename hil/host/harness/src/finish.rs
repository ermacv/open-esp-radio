//! Ending a session: whether the device under test still runs the built
//! image and left no request unconfirmed. The board's hardware end is the
//! LAB service's alone: when the lease ends it resets the board into its
//! image and reports what it left unavailable, so the
//! harness climbs no reset ladder of its own. The cleanup is kept apart
//! from the cases' verdicts: it keeps a pass from passing and never turns a
//! failed case into a pass.

use std::time::Duration;

use oer_board_host_link::{CallError, Link};

/// What a case needs from the stand's board: a reset into its image and its
/// console.
pub(crate) trait Board {
    /// Reset the board through the first reset its stand file lists.
    fn reset(&self) -> Result<(), String>;
    /// Cycle the power of the board's hub port: a power-on start.
    fn power_cycle(&self) -> Result<(), String>;
    /// Examine the board by its JTAG without a reset (`Operation::Examine`):
    /// each hart's registers or why it was not read, and the reset cause.
    fn examine(&self) -> Result<serde_json::Value, String>;
    /// A link on the board's console, opened without a reset.
    fn connect(&self) -> Result<Link, String>;
    /// Write the scenario's guest and start it: its console.
    fn takes_its_guest(&self) -> Result<Box<dyn crate::guest::Wire>, String>;
    /// Write the scenario's own image again and start it.
    fn takes_its_own(&self) -> Result<(), String>;
}

/// How long finishing waits for the device.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Waits {
    /// One `GetHello` of the running boot.
    pub probe: Duration,
}

/// How the cases left the device.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ending {
    /// The last boot has a request whose outcome is unknown.
    pub unconfirmed: bool,
}

/// How the device under test ended the session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Cleanup {
    /// It runs the built image and left no request unconfirmed.
    Clean,
    /// A request of its last boot has no known outcome.
    Unconfirmed,
    /// The built image did not answer at the end.
    Unanswered,
    /// The program was cancelled before the device was checked.
    Cancelled,
    /// The LAB service ended the lease without confirming the board's end
    /// state, after `cleanup`.
    Unreleased {
        cleanup: Box<Cleanup>,
        reason: String,
    },
}

impl Cleanup {
    /// Why the cleanup keeps a passing scenario from passing; `None` when
    /// the device was left as the cases found it.
    pub fn problem(&self) -> Option<String> {
        match self {
            Self::Clean => None,
            Self::Unconfirmed => {
                Some("a request of the device's last boot has no known outcome".to_owned())
            }
            Self::Unanswered => Some("the built image did not answer at the end".to_owned()),
            Self::Cancelled => Some("cancelled before the device was checked".to_owned()),
            Self::Unreleased { cleanup, reason } => Some(format!(
                "{}; the LAB service ended the lease with {reason}",
                cleanup
                    .problem()
                    .unwrap_or_else(|| "the device was left clean".to_owned())
            )),
        }
    }

    /// This cleanup, then the end of the lease the LAB service reported.
    pub fn released(self, ended: Result<(), String>) -> Self {
        match ended {
            Ok(()) => self,
            Err(reason) => Self::Unreleased {
                cleanup: Box::new(self),
                reason,
            },
        }
    }
}

/// Finish with the device behind `link`, which should run image
/// `image_crc32`: probe it once. The link stays with the session until the
/// lease ends.
pub(crate) fn finish(
    link: Option<&Link>,
    image_crc32: u32,
    ending: Ending,
    waits: Waits,
) -> Cleanup {
    if oer_host_os_process::cancellation_requested() {
        return Cleanup::Cancelled;
    }
    let Some(link) = link else {
        return Cleanup::Unanswered;
    };
    if !answers(link, image_crc32, waits) {
        return Cleanup::Unanswered;
    }
    if ending.unconfirmed {
        return Cleanup::Unconfirmed;
    }
    Cleanup::Clean
}

/// Whether the running boot of `link` answers `GetHello` as the built
/// image; a reboot since the last case is followed once.
fn answers(link: &Link, image_crc32: u32, waits: Waits) -> bool {
    let mut boot = match link.boot(waits.probe) {
        Ok(boot) => boot,
        Err(_) => return false,
    };
    for _ in 0..2 {
        match link.hello_again(&boot, waits.probe) {
            Ok(hello) => return hello.image == image_crc32,
            Err(CallError::Rebooted { boot_id }) => {
                boot = match link.boot(waits.probe) {
                    Ok(next) if boot_id.is_none_or(|seen| seen == next.boot_id) => next,
                    _ => return false,
                };
            }
            Err(_) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests;
