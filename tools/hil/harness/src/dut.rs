//! The device under test during the cases: its link and the board that
//! resets it. A reset closes the link, takes the first rung of the board's
//! ladder and opens the console again, so the cases see a new boot of the
//! same image. The new console answers also a device the rung did not
//! restart, so the reset counts only when another boot answers than the
//! last one seen, which outlives a link a failed reset dropped.
//!
//! A device that restarts by itself (the fatal path's software reset)
//! leaves USB and enumerates again: the console opened at once is the old
//! one, and its line closes. That close is the restart itself, so the
//! console is opened again, a bounded number of times, until another boot
//! answers.

use std::time::Duration;

use oer_tools_hil_link::{Boot, Link, LinkError};

use crate::finish::Board;

/// How long a reset boot may take to say Hello.
const RESET_HELLO: Duration = Duration::from_secs(10);
/// How often the console is opened again after a device's own restart,
/// and the pause before each: the bound of a USB re-enumeration (a stand
/// board comes back on USB 1.6 s after its power) many times over.
const RESTART_REOPENS: usize = 20;
const RESTART_PAUSE: Duration = Duration::from_millis(500);

pub(crate) struct Dut<'a> {
    link: Option<Link>,
    /// The last boot seen while no link shows one.
    seen: Option<u64>,
    board: &'a dyn Board,
    image_crc32: u32,
    /// What the run's image was built with.
    built: oer_tools_image_bundle::BuildChoice,
    hello: Duration,
    /// The reopenings a device's own restart may take, and the pause
    /// before each.
    reopens: usize,
    pause: Duration,
}

impl<'a> Dut<'a> {
    /// The device on `link` of `board`, running the image of `image_crc32`
    /// built with `built`.
    pub(crate) fn new(
        link: Option<Link>,
        board: &'a dyn Board,
        image_crc32: u32,
        built: oer_tools_image_bundle::BuildChoice,
    ) -> Self {
        Self {
            link,
            seen: None,
            board,
            image_crc32,
            built,
            hello: RESET_HELLO,
            reopens: RESTART_REOPENS,
            pause: RESTART_PAUSE,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_reopens(mut self, reopens: usize, pause: Duration) -> Self {
        self.reopens = reopens;
        self.pause = pause;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_hello(mut self, hello: Duration) -> Self {
        self.hello = hello;
        self
    }

    pub(crate) fn image_crc32(&self) -> u32 {
        self.image_crc32
    }

    /// The last boot seen, also after a failed reset dropped its link.
    pub(crate) fn last_boot(&self) -> Option<u64> {
        self.link
            .as_ref()
            .and_then(Link::running_boot_id)
            .or(self.seen)
    }

    pub(crate) fn into_link(self) -> Option<Link> {
        self.link
    }
}

/// Why a console's reopening did not continue on the running boot.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Reopening {
    /// Another boot (or another image) answered: the device restarted.
    Restarted(String),
    /// No console answered within the bound.
    NoConsole(String),
    /// No running boot is known: there is nothing to continue on. Nothing
    /// was done; the link is kept.
    NoRunningBoot,
}

/// What a case's context needs of the device under test.
pub(crate) trait Device {
    /// The link, while the device answers on one.
    fn link(&self) -> Option<&Link>;
    /// Reset the device and return its new boot of the built image.
    fn reset(&mut self) -> Result<Boot, String>;
    /// Return the new boot of the built image the device started by itself,
    /// without a reset of the board.
    fn follow_restart(&mut self) -> Result<Boot, String>;
    /// Return the boot that was running, answering on a console the device
    /// opened again without a restart (its USB enumerated anew), and the
    /// reopenings that found no console before it.
    fn reopen_console(&mut self) -> Result<(Boot, usize), Reopening>;
    /// Run `request` on the lab router under the run's lease.
    fn router(
        &self,
        request: oer_tools_lab_client::protocol::RouterOperation,
    ) -> Result<serde_json::Value, String>;
    /// What the image the device runs was built with.
    fn built(&self) -> &oer_tools_image_bundle::BuildChoice;
}

impl Device for Dut<'_> {
    fn link(&self) -> Option<&Link> {
        self.link.as_ref()
    }

    fn built(&self) -> &oer_tools_image_bundle::BuildChoice {
        &self.built
    }

    fn reset(&mut self) -> Result<Boot, String> {
        let previous = self.last_boot();
        self.seen = previous;
        // The rung needs the console the link holds.
        self.link = None;
        self.board.reset()?;
        self.reconnect(previous, "the reset")
    }

    fn follow_restart(&mut self) -> Result<Boot, String> {
        let previous = self.last_boot();
        self.seen = previous;
        // The console opens again on the device's new boot.
        self.link = None;
        let what = "the device's restart";
        let (link, answered, _) = self.reopen(what)?;
        self.take(link, answered, previous, what)
    }

    fn reopen_console(&mut self) -> Result<(Boot, usize), Reopening> {
        let previous = self.last_boot().ok_or(Reopening::NoRunningBoot)?;
        self.seen = Some(previous);
        self.link = None;
        let what = "the console's reopening";
        let (link, answered, reopenings) = self.reopen(what).map_err(Reopening::NoConsole)?;
        self.seen = link.running_boot_id().or(Some(previous));
        let boot =
            answered.map_err(|error| Reopening::NoConsole(format!("after {what}: {error}")))?;
        if boot.boot_id != previous {
            return Err(Reopening::Restarted(format!(
                "after {what} boot {:016x} answered, not the running {previous:016x}",
                boot.boot_id
            )));
        }
        if boot.hello.image_crc32 != self.image_crc32 {
            return Err(Reopening::Restarted(format!(
                "after {what} the board runs image {:08x}, not the built {:08x}",
                boot.hello.image_crc32, self.image_crc32
            )));
        }
        self.link = Some(link);
        Ok((boot, reopenings))
    }

    fn router(
        &self,
        request: oer_tools_lab_client::protocol::RouterOperation,
    ) -> Result<serde_json::Value, String> {
        self.board.router(request)
    }
}

impl Dut<'_> {
    /// Open the console again, a bounded number of times with a pause before
    /// each, until one answers anything but a closed line: a board away from
    /// USB has no console to open yet, and a line that closes is the old
    /// console's. The link, what it answered, and the reopenings before it.
    fn reopen(&mut self, what: &str) -> Result<(Link, Result<Boot, LinkError>, usize), String> {
        let mut last = String::from("no reopening was made");
        for reopening in 0..self.reopens {
            let link = match self.board.connect() {
                Ok(link) => link,
                Err(error) => {
                    last = error;
                    std::thread::sleep(self.pause);
                    continue;
                }
            };
            let answered = link.boot(self.hello);
            if let Err(error @ LinkError::Transport(_)) = &answered {
                self.seen = link.running_boot_id().or(self.seen);
                last = error.to_string();
                std::thread::sleep(self.pause);
                continue;
            }
            return Ok((link, answered, reopening));
        }
        Err(format!(
            "after {what}: no console answered within {} reopenings: {last}",
            self.reopens
        ))
    }

    /// Open the console again and take the boot that answers: it counts only
    /// when another boot answers than `previous` and runs the built image.
    fn reconnect(&mut self, previous: Option<u64>, what: &str) -> Result<Boot, String> {
        let link = self.board.connect()?;
        let answered = link.boot(self.hello);
        self.take(link, answered, previous, what)
    }

    /// Take the boot that answered on `link`: it counts only when another
    /// boot answers than `previous` and runs the built image.
    fn take(
        &mut self,
        link: Link,
        answered: Result<Boot, LinkError>,
        previous: Option<u64>,
        what: &str,
    ) -> Result<Boot, String> {
        // A frame names its boot also when the boot's Hello does not come.
        self.seen = link.running_boot_id().or(previous);
        let boot = answered.map_err(|error| format!("after {what}: {error}"))?;
        if previous == Some(boot.boot_id) {
            // The device runs on: its link serves the cases that follow.
            self.link = Some(link);
            return Err(format!(
                "{what} did not restart the device: boot {:016x} answered again",
                boot.boot_id
            ));
        }
        if boot.hello.image_crc32 != self.image_crc32 {
            return Err(format!(
                "after {what} the board runs image {:08x}, not the built {:08x}",
                boot.hello.image_crc32, self.image_crc32
            ));
        }
        self.link = Some(link);
        Ok(boot)
    }
}
#[cfg(test)]
mod tests;
