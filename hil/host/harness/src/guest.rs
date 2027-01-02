//! Another program on the board of a case for a while: an image of the ESP-IDF catalog, spoken to by the lines of the
//! stand's peers ([`oer_lab_access::peer_line`]). It is a guest: the case's device lends its board to it, and has it back,
//! with the scenario's own image, as the guest goes, whichever way the case ends.

use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use oer_lab_access::peer_line::{self, Line, Report};
use oer_portable_time_values::Instant;

use crate::{Cause, Cx, DeviceCx, Failure, by_the_link};

/// The octets of a guest's console, both ways.
pub(crate) trait Wire {
    /// # Errors
    /// The console is over.
    fn send(&self, octets: &[u8]) -> Result<(), String>;
    /// What came next; none where nothing did `within`, or before the run was cancelled.
    ///
    /// # Errors
    /// The console ended, and why.
    fn next(&self, within: Duration) -> Result<Option<Vec<u8>>, String>;
    /// Whether the run is cancelled: nothing more is asked of the guest then.
    fn cancelled(&self) -> bool;
}

impl Wire for oer_lab_access::console::Console {
    fn send(&self, octets: &[u8]) -> Result<(), String> {
        self.1.send(octets)
    }

    fn next(&self, within: Duration) -> Result<Option<Vec<u8>>, String> {
        let began = std::time::Instant::now();
        loop {
            let left = within.saturating_sub(began.elapsed());
            match self.0.recv_timeout(left.min(LOOKS)) {
                Ok(came) => return came.map(Some),
                Err(RecvTimeoutError::Timeout) if left > LOOKS && !self.cancelled() => {}
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("the console is over".to_owned());
                }
            }
        }
    }

    fn cancelled(&self) -> bool {
        oer_host_os_process::cancellation_requested()
    }
}

/// How often a wait on a guest looks whether the run is cancelled.
const LOOKS: Duration = Duration::from_millis(100);

/// How long a guest may take from its start to its first line.
const READY: Duration = Duration::from_secs(10);

/// The guest on the board of a device. The device has no link meanwhile, so nothing that a case asks of it is judged; all
/// else of the case is lent by [`Self::case`].
pub struct Guest<'c, 'a> {
    cx: &'c mut Cx<'a>,
    /// Whose board it is on.
    role: &'static str,
    /// Its console; none once the board is given back, by [`Self::ends`] or by the destructor.
    wire: Option<Box<dyn Wire>>,
    /// What came behind the last whole line.
    came: Vec<u8>,
}

impl<'c, 'a> Guest<'c, 'a> {
    /// The guest whose console is `wire`, once it says that it is ready and speaks `protocol`.
    pub(crate) fn ready(
        cx: &'c mut Cx<'a>,
        role: &'static str,
        wire: Box<dyn Wire>,
        protocol: u32,
    ) -> Result<Self, Failure> {
        let mut guest = Self {
            cx,
            role,
            wire: Some(wire),
            came: Vec::new(),
        };
        let ends = guest.cx.time.until(READY)?;
        loop {
            match guest.line(ends)? {
                Some(Line::Ready { protocol: says, .. }) if says == protocol => return Ok(guest),
                Some(Line::Ready { protocol: says, .. }) => {
                    let why = format!("the guest speaks protocol {says}, not {protocol}");
                    return Err(Failure::Defect(why));
                }
                Some(_) => {}
                None => return Err(by_the_link("the guest was not ready".to_owned())),
            }
        }
    }

    /// Ask `command` and wait up to `within` for its answer: the reports that came before it. Of the command its first word
    /// alone is ever told, for the others may be a secret.
    ///
    /// # Errors
    /// The case is not judged: the guest refused, answered nothing, or is gone, or the run is cancelled.
    pub fn ask(&mut self, command: &str, within: Duration) -> Result<Vec<Report>, Failure> {
        self.goes_on()?;
        let name = command.split(' ').next().unwrap_or_default().to_owned();
        let ends = self.cx.time.until(within)?;
        self.wire()?
            .send(format!("{command}\n").as_bytes())
            .map_err(by_the_link)?;
        let mut reports = Vec::new();
        loop {
            match self.line(ends)? {
                Some(Line::Ok { command }) if command == name => return Ok(reports),
                Some(Line::Err { command, reason }) if command == name => {
                    let why = format!("the guest refused {name}: {reason}");
                    return Err(Failure::NotJudged(Cause::Stand, why));
                }
                Some(Line::Report(report) | Line::Ready { report, .. }) => reports.push(report),
                Some(Line::Ok { .. } | Line::Err { .. }) => {}
                None => return Err(by_the_link(format!("the guest did not answer {name}"))),
            }
        }
    }

    /// The case, for what it does beside its guest: the stand's equipment and its measurements.
    pub fn case(&mut self) -> &mut Cx<'a> {
        self.cx
    }

    /// The guest goes: the board has the scenario's image again, and the device a new boot of it.
    ///
    /// # Errors
    /// The case is not judged: the board or its console did not come back.
    pub fn ends(mut self) -> Result<(), Failure> {
        self.give_back()
    }

    fn give_back(&mut self) -> Result<(), Failure> {
        let Some(wire) = self.wire.take() else {
            return Ok(());
        };
        // The write needs the console.
        drop(wire);
        self.device()?.own_again()
    }

    fn device(&mut self) -> Result<&mut DeviceCx<'a>, Failure> {
        self.cx.device(self.role)
    }

    fn wire(&self) -> Result<&dyn Wire, Failure> {
        self.wire
            .as_deref()
            .ok_or_else(|| by_the_link("the guest is gone".to_owned()))
    }

    fn goes_on(&self) -> Result<(), Failure> {
        if self.wire()?.cancelled() {
            let why = "the guest was left: the run is cancelled".to_owned();
            return Err(Failure::NotJudged(Cause::Cancelled, why));
        }
        Ok(())
    }

    /// The next line of the protocol; none where none came by `ends`. Others are the guest's own.
    fn line(&mut self, ends: Instant) -> Result<Option<Line>, Failure> {
        loop {
            while let Some(end) = self.came.iter().position(|octet| *octet == b'\n') {
                let line: Vec<u8> = self.came.drain(..=end).collect();
                if let Some(line) = peer_line::parse(&String::from_utf8_lossy(&line)) {
                    return Ok(Some(line));
                }
            }
            self.goes_on()?;
            let left = self.cx.time.rest(ends);
            if left.is_zero() {
                return Ok(None);
            }
            match self.wire()?.next(left).map_err(by_the_link)? {
                Some(octets) => self.came.extend(octets),
                None => {
                    self.goes_on()?;
                    return Ok(None);
                }
            }
        }
    }
}

impl Drop for Guest<'_, '_> {
    fn drop(&mut self) {
        // The device has no link then, which the runner says of the cases behind this one.
        if let Err(why) = self.give_back() {
            eprintln!("hil: the board did not come back from its guest: {why:?}");
        }
    }
}

#[cfg(test)]
mod tests;
