//! The one way to the phone: `adb`, with a script that goes over its standard
//! input, so neither a passphrase nor a network's name is in an argument list.
//! What `adb` says of itself names the phone's serial number, so an error here says
//! which of the known things it said.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use oer_host_os_process::deadline::Deadline;
use oer_host_os_process::ending::Outcome;
use oer_host_os_process::{Captured, Parent, Program, Stream};
use oer_lab_model::Secret;

use crate::Result;

/// The phone's shell.
pub trait Shell {
    /// What `script` printed, when it exited with 0 within `wait`.
    ///
    /// # Errors
    /// Why not: never what it printed.
    fn run(&mut self, script: &str, wait: Duration) -> Result<String>;

    /// Wait.
    ///
    /// # Errors
    /// The operation is to stop.
    fn pause(&mut self, wait: Duration) -> Result<()>;

    /// The time, from some beginning on.
    fn now(&self) -> Duration;
}

/// How often a wait looks whether it is to stop.
const LOOK: Duration = Duration::from_millis(50);
/// How long `adb` may take to start its own server.
const SERVER: Duration = Duration::from_secs(10);

pub struct Adb {
    parent: Parent,
    serial: Secret,
    stop: Arc<AtomicBool>,
    began: Instant,
}

impl Adb {
    /// The phone of this serial number. Its waits end once `stop` is set.
    pub fn new(parent: Parent, serial: Secret, stop: Arc<AtomicBool>) -> Self {
        Self {
            parent,
            serial,
            stop,
            began: Instant::now(),
        }
    }

    /// `adb` starts a server of its own that outlives it. Started here, it holds no pipe that a script's
    /// answer is read from.
    fn serves(&self) -> Result<()> {
        let mut program = Program::new("adb");
        program
            .arg("start-server")
            .stdin(Stream::null())
            .stdout(Stream::null())
            .stderr(Stream::null());
        let ended = oer_host_os_process::owned::Child::spawn(self.parent, &mut program)
            .map_err(|error| format!("cannot run adb: {error}"))?
            .wait_with_output_or_end(Deadline::after(Instant::now(), SERVER))
            .map_err(|error| format!("cannot wait for adb: {error}"))?;
        match ended.answer {
            Ok(Outcome::Exited(status)) if status.success() => Ok(()),
            Ok(_) => Err("adb did not start its server".to_owned()),
            Err(error) => Err(format!("adb did not end: {error}")),
        }
    }
}

impl Shell for Adb {
    fn run(&mut self, script: &str, wait: Duration) -> Result<String> {
        self.serves()?;
        let mut program = Program::new("adb");
        program
            .args(["-s", self.serial.expose(), "shell", "-T", "sh"])
            .stdin(Stream::piped())
            .stdout(Stream::piped())
            .stderr(Stream::piped());
        let mut child = oer_host_os_process::owned::Child::spawn(self.parent, &mut program)
            .map_err(|error| format!("cannot run adb: {error}"))?;
        // A script is far below a pipe's capacity: the write waits for nobody. An `adb` that found no phone may
        // be gone by now, and its exit says more than the pipe's.
        let written = child
            .stdin
            .take()
            .map(|mut input| input.write_all(script.as_bytes()));
        let Captured {
            answer,
            stdout,
            stderr,
        } = child
            .wait_with_output_or_end(Deadline::after(Instant::now(), wait))
            .map_err(|error| format!("cannot read adb's output: {error}"))?;
        let status = match answer {
            Ok(Outcome::Exited(status)) => status,
            Ok(Outcome::EndedBefore(ending)) => ending.status(),
            Ok(Outcome::DeadlinePassed(_)) => {
                return Err(format!("the phone gave no answer in {} s", wait.as_secs()));
            }
            Ok(Outcome::Cancelled(_)) => return Err(oer_host_os_process::Cancelled.to_string()),
            Err(error) => return Err(format!("adb did not end: {error}")),
        };
        if !status.success() {
            return Err(failure(&stderr.bytes, status.code()));
        }
        if !matches!(written, Some(Ok(()))) || stdout.stopped.is_some() {
            return Err("the phone's answer is not whole".to_owned());
        }
        String::from_utf8(stdout.bytes).map_err(|_| "the phone's answer is no text".to_owned())
    }

    fn pause(&mut self, wait: Duration) -> Result<()> {
        let deadline = Deadline::after(Instant::now(), wait);
        while !deadline.has_passed(Instant::now()) {
            if self.stop.load(Ordering::SeqCst) {
                return Err("the operation was stopped".to_owned());
            }
            oer_host_os_process::sleep(LOOK).map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn now(&self) -> Duration {
        self.began.elapsed()
    }
}

/// Why `adb` gave no answer, by what it wrote and its exit code, without the serial number that it names.
fn failure(wrote: &[u8], code: Option<i32>) -> String {
    let wrote = String::from_utf8_lossy(wrote);
    let says = |words: &[&str]| words.iter().any(|word| wrote.contains(word));
    if says(&["unauthorized"]) {
        "the phone does not allow this computer: its owner answers the question on its screen"
            .to_owned()
    } else if says(&["not found", "no devices", "offline"]) {
        "the phone is not on USB, or its debugging is off".to_owned()
    } else {
        match code {
            Some(code) => format!("the phone's shell ended with {code}"),
            None => "adb was ended by a signal".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_says_what_is_wrong_and_not_the_serial_number() {
        for (wrote, code, says) in [
            ("adb: device '0a1b2c3d' not found\n", Some(1), "not on USB"),
            ("adb: no devices/emulators found\n", Some(1), "not on USB"),
            ("adb: device offline\n", Some(1), "not on USB"),
            (
                "adb: device unauthorized.\nThis adb server's $ADB_VENDOR_KEYS is not set\n",
                Some(1),
                "does not allow",
            ),
            ("0a1b2c3d said something\n", Some(4), "ended with 4"),
            ("", None, "signal"),
        ] {
            let why = failure(wrote.as_bytes(), code);
            assert!(why.contains(says), "{why}");
            assert!(!why.contains("0a1b2c3d"), "{why}");
        }
    }
}
