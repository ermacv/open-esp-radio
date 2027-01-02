//! A shell of this host whose programs may work its network: the launcher raises the three capabilities of the
//! one-time setup (`lab/linux-net/README.md`), and the script goes over standard input.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use oer_host_os_process::deadline::Deadline;
use oer_host_os_process::ending::Outcome;
use oer_host_os_process::owned::Child;
use oer_host_os_process::{Captured, Parent, Program, Stream};
use oer_lab_capture::Machine;
use oer_lab_fixture::linux_net::launcher_in;

use crate::Result;

/// The longest that a script may take which is not a capture.
const SHORT: Duration = Duration::from_secs(20);
const RAISED: &str = "+net_admin,+net_raw,+net_bind_service";

#[derive(Clone)]
pub struct Shell {
    parent: Parent,
    launcher: PathBuf,
}

impl Shell {
    /// By the launcher of the user whose home the environment names.
    ///
    /// # Errors
    /// It names none.
    pub fn new(parent: Parent) -> Result<Self> {
        let launcher =
            launcher_in(|name| std::env::var_os(name)).map_err(|error| error.to_string())?;
        Ok(Self { parent, launcher })
    }
}

impl Machine for Shell {
    fn run(&mut self, script: &str) -> Result<String> {
        let Captured {
            answer,
            stdout,
            stderr,
        } = self
            .start(script)?
            .wait_with_output_or_end(Deadline::after(Instant::now(), SHORT))
            .map_err(|error| format!("cannot read a program's output: {error}"))?;
        let status = match answer {
            Ok(Outcome::Exited(status)) => status,
            Ok(Outcome::EndedBefore(ending)) => ending.status(),
            Ok(Outcome::DeadlinePassed(_)) => {
                return Err(format!(
                    "the laptop's radio: no answer in {} s",
                    SHORT.as_secs()
                ));
            }
            Ok(Outcome::Cancelled(_)) => return Err(oer_host_os_process::Cancelled.to_string()),
            Err(error) => return Err(format!("a program did not end: {error}")),
        };
        if !status.success() {
            return Err(format!(
                "the laptop's radio: {status}: {}",
                String::from_utf8_lossy(&stderr.bytes).trim()
            ));
        }
        String::from_utf8(stdout.bytes).map_err(|_| "a program's answer is no text".to_owned())
    }

    fn start(&self, script: &str) -> Result<Child> {
        let mut program = Program::new(&self.launcher);
        program
            .args(["--inh-caps", RAISED, "--ambient-caps", RAISED, "--"])
            .args(["/bin/sh", "-s"])
            .stdin(Stream::piped())
            .stdout(Stream::piped())
            .stderr(Stream::piped());
        let mut child = Child::spawn(self.parent, &mut program).map_err(|error| {
            format!(
                "cannot run {} ({error}): lab/linux-net/README.md, one-time setup",
                self.launcher.display()
            )
        })?;
        // A script is far below a pipe's capacity: the write waits for nobody.
        child
            .stdin
            .take()
            .ok_or("the shell has no input")?
            .write_all(script.as_bytes())
            .map_err(|error| format!("cannot hand the shell its script: {error}"))?;
        Ok(child)
    }

    fn another(&self) -> Self {
        self.clone()
    }
}
