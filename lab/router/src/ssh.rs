//! The one way to the stand's OpenWrt hosts (the router, the station
//! fixture, the air observer): non-interactive SSH running a script that
//! goes over stdin, so no value of the stand file but the target itself is
//! ever in an argument list (local or remote `ps`).

use std::{fmt, io::Write as _, time::Duration};

use oer_lab_capture::stderr::read_stderr;

mod record;
pub use record::{CommandLog, CommandObservation, CommandRecord};

pub type Result<T> = std::result::Result<T, String>;

/// The longest one script may take, connection included.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs one script on the router.
pub trait Remote {
    /// `script`'s standard output when it exits 0; otherwise why not,
    /// naming neither the router nor the script.
    fn run(&mut self, script: &str) -> Result<String>;
    /// Wait `duration` between two reads of the router.
    fn pause(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// `ssh -o BatchMode=yes -o ConnectTimeout=5 <target> sh -s`, the script
/// on its stdin: never prompts, never waits longer than
/// [`COMMAND_TIMEOUT`]; `ssh` starts under `parent`.
pub struct Ssh {
    parent: oer_host_os_process::Parent,
    target: String,
    log: Option<CommandLog>,
}

impl fmt::Debug for Ssh {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Ssh(<target hidden>)")
    }
}

impl Ssh {
    /// SSH to `target`: letters, digits, `.`, `_`, `-` and `@`, not starting
    /// with `-`.
    pub fn new(parent: oer_host_os_process::Parent, target: &str) -> Result<Self> {
        if !token(target) {
            return Err(
                "[router].ssh_target holds characters other than letters, digits, \
                 `.`, `_`, `-` and `@`, or starts with `-`"
                    .to_owned(),
            );
        }
        Ok(Self {
            parent,
            target: target.to_owned(),
            log: None,
        })
    }

    pub fn with_log(mut self, log: CommandLog) -> Self {
        self.log = Some(log);
        self
    }

    /// Another command connection to the same host, with the same run sink.
    pub fn parallel(&self) -> Self {
        Self {
            parent: self.parent,
            target: self.target.clone(),
            log: self.log.clone(),
        }
    }

    pub fn observe(&self, script: &str) -> CommandObservation {
        CommandObservation::new(self.log.clone(), script)
    }

    /// The command; the script is not in it.
    fn command(&self) -> oer_host_os_process::Program {
        use oer_host_os_process::Stream;
        let mut ssh = oer_host_os_process::Program::new("ssh");
        ssh.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
            .arg(&self.target)
            .args(["sh", "-s"])
            .stdin(Stream::piped())
            .stdout(Stream::piped())
            .stderr(Stream::piped());
        ssh
    }

    /// `script`'s run on the host within `timeout`, whatever its exit
    /// status: what a caller that reads the status or the error output
    /// itself takes. The crate's capture reads both streams: a wait that
    /// ends `ssh` (a timeout, a cancellation) or fails to keeps what was
    /// read, and no reader outlives the answer.
    pub fn output(&self, script: &str, timeout: Duration) -> Result<std::process::Output> {
        use oer_host_os_process::ending::Outcome;
        let captured = self
            .start(script)?
            .wait_with_output_or_end(oer_host_os_process::deadline::Deadline::after(
                std::time::Instant::now(),
                timeout,
            ))
            .map_err(|error| format!("cannot read ssh's output: {error}"));
        let oer_host_os_process::Captured {
            answer,
            stdout,
            stderr,
        } = match captured {
            Ok(captured) => captured,
            Err(error) => {
                self.observe(script).finish(None, "", Some(&error));
                return Err(error);
            }
        };
        let diagnostics = read_stderr(stderr.bytes.as_slice(), |_| {});
        let (status, waited) = match answer {
            Ok(Outcome::Exited(status)) => (Some(status), Ok(status)),
            Ok(Outcome::EndedBefore(ending)) => (Some(ending.status()), Ok(ending.status())),
            Ok(Outcome::DeadlinePassed(ending)) => (
                Some(ending.status()),
                Err(format!("no answer within {} s", timeout.as_secs())),
            ),
            Ok(Outcome::Cancelled(ending)) => (
                Some(ending.status()),
                Err(format!("ssh failed: {}", oer_host_os_process::Cancelled)),
            ),
            Err(failed) => (failed.exited(), Err(format!("ssh failed: {failed}"))),
        };
        let error = failure(diagnostics.error.as_deref(), &waited, &stdout, &stderr);
        self.observe(script)
            .finish(status, &diagnostics.text, error.as_deref());
        if let Some(error) = error {
            return Err(error);
        }
        Ok(std::process::Output {
            status: waited?,
            stdout: stdout.bytes,
            stderr: diagnostics.text.into_bytes(),
        })
    }

    /// Start a script with piped output, owned by the caller until stopped.
    /// Streaming observers consume and filter both streams in memory.
    pub fn start(&self, script: &str) -> Result<oer_host_os_process::owned::Child> {
        let mut child = oer_host_os_process::owned::Child::spawn(self.parent, &mut self.command())
            .map_err(|error| {
                let error = format!("cannot run ssh: {error}");
                self.observe(script).finish(None, "", Some(&error));
                error
            })?;
        // A script far below the pipe's capacity: the write never waits for
        // ssh to read.
        let written = child
            .stdin
            .take()
            .ok_or("ssh has no stdin")?
            .write_all(script.as_bytes())
            .map_err(|error| format!("cannot hand ssh the script: {error}"));
        if let Err(error) = written {
            let _ = child.stop();
            let diagnostics = child
                .take_stderr()
                .map(|reader| read_stderr(reader, |_| {}));
            self.observe(script).finish(
                child.try_wait().ok().flatten(),
                diagnostics
                    .as_ref()
                    .map_or("", |diagnostics| diagnostics.text.as_str()),
                Some(&error),
            );
            return Err(error);
        }
        Ok(child)
    }
}

/// Why a run of `ssh` is no output: what its stderr diagnosed, else its
/// failed wait, else a stream not read to its end after the exit, which
/// keeps the exit's status beside the reader's error; none for an output.
fn failure(
    diagnosed: Option<&str>,
    waited: &Result<std::process::ExitStatus>,
    stdout: &oer_host_os_process::StreamRead,
    stderr: &oer_host_os_process::StreamRead,
) -> Option<String> {
    let unread = [("stderr", stderr), ("stdout", stdout)]
        .into_iter()
        .find_map(|(name, read)| read.stopped.as_ref().map(|stopped| (name, stopped)));
    match (diagnosed, waited, unread) {
        (Some(diagnosed), _, _) => Some(diagnosed.to_owned()),
        (None, Err(waited), _) => Some(waited.clone()),
        (None, Ok(status), Some((name, stopped))) => Some(format!(
            "cannot read router {name} to its end ({stopped}); ssh exited with {status}"
        )),
        (None, Ok(_), None) => None,
    }
}

/// The script that prints a host's boot identity.
pub const BOOT_ID: &str = "cat /proc/sys/kernel/random/boot_id";

/// The resource key a lease claims an OpenWrt host by, from the boot
/// identity it printed: one owner covers the whole boot of the host,
/// whichever SSH alias or radio interface a caller uses.
pub fn host_key(boot_id: &str) -> Result<String> {
    let identity = boot_id.trim();
    if identity.len() != 36
        || !identity.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
    {
        return Err("OpenWrt host did not return a valid boot identity".to_owned());
    }
    Ok(format!(
        "openwrt-host-boot:{}",
        identity.to_ascii_lowercase()
    ))
}

impl oer_lab_capture::Machine for Ssh {
    fn run(&mut self, script: &str) -> Result<String> {
        Remote::run(self, script)
    }
    fn start(&self, script: &str) -> Result<oer_host_os_process::owned::Child> {
        Ssh::start(self, script)
    }
    fn another(&self) -> Self {
        self.parallel()
    }
}

impl Remote for Ssh {
    fn run(&mut self, script: &str) -> Result<String> {
        let output = self.output(script, COMMAND_TIMEOUT)?;
        match output.status.code() {
            Some(0) => String::from_utf8(output.stdout)
                .map_err(|_| "the router's answer is not UTF-8".to_owned()),
            Some(255) => Err(
                "ssh could not reach the router or was refused (exit 255; BatchMode needs a \
                 loaded key)"
                    .to_owned(),
            ),
            Some(code) => Err(format!("the remote script exited with {code}")),
            None => Err("ssh was killed by a signal".to_owned()),
        }
    }
}

/// Letters, digits, `.`, `_`, `-` and `@`, not empty, not starting with `-`.
pub(crate) fn token(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'@'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: &str = "made-up-router.lab";

    #[test]
    fn a_stream_not_read_to_its_end_after_the_exit_keeps_the_status_in_the_failure() {
        use std::os::unix::process::ExitStatusExt as _;
        let read = |stopped: Option<std::io::Error>| oer_host_os_process::StreamRead {
            bytes: b"half".to_vec(),
            stopped,
        };
        let exited = Ok(std::process::ExitStatus::from_raw(0));
        let cut = failure(
            None,
            &exited,
            &read(None),
            &read(Some(std::io::Error::other("a read failed"))),
        )
        .unwrap();
        assert!(
            cut.contains("stderr") && cut.contains("a read failed"),
            "{cut}"
        );
        assert!(cut.contains("exit status: 0"), "{cut}");
        assert_eq!(failure(None, &exited, &read(None), &read(None)), None);
        assert_eq!(
            failure(Some("refused"), &exited, &read(None), &read(None)).as_deref(),
            Some("refused")
        );
    }

    #[test]
    fn the_argument_list_holds_the_target_and_no_other_value() {
        // Not run: only its command line is checked.
        let command = Ssh::new(oer_host_os_process::Parent::test_owner(), TARGET)
            .unwrap()
            .command();
        assert_eq!(command.get_program(), "ssh");
        assert_eq!(
            command
                .get_args()
                .map(|argument| argument.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=5",
                TARGET,
                "sh",
                "-s"
            ]
        );
    }

    #[test]
    fn a_host_is_claimed_by_its_boot() {
        assert_eq!(
            host_key("9A1B2C3D-0000-4000-8000-00000000000A\n").unwrap(),
            "openwrt-host-boot:9a1b2c3d-0000-4000-8000-00000000000a"
        );
        assert!(host_key("not a boot id").is_err());
    }

    #[test]
    fn the_target_is_a_plain_token_and_never_shown() {
        assert!(
            Ssh::new(
                oer_host_os_process::Parent::test_owner(),
                "-oProxyCommand=x"
            )
            .is_err()
        );
        assert!(Ssh::new(oer_host_os_process::Parent::test_owner(), "host name").is_err());
        assert!(Ssh::new(oer_host_os_process::Parent::test_owner(), "").is_err());
        assert!(
            Ssh::new(
                oer_host_os_process::Parent::test_owner(),
                "user@lab-router.local"
            )
            .is_ok()
        );
        let ssh = Ssh::new(oer_host_os_process::Parent::test_owner(), TARGET).unwrap();
        assert!(!format!("{ssh:?}").contains("made-up"));
        let error =
            Ssh::new(oer_host_os_process::Parent::test_owner(), "made-up router").unwrap_err();
        assert!(!error.contains("made-up"), "{error}");
    }
}
