#![expect(
    clippy::allow_attributes,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    let_underscore_drop,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![expect(
    clippy::let_underscore_must_use,
    reason = "host tool: the rule covers the code an image reaches"
)]
#![deny(unsafe_code, clippy::undocumented_unsafe_blocks)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![expect(
    clippy::arithmetic_side_effects,
    reason = "host tool: the ban covers the code an image reaches"
)]

//! Direct subprocess arguments and owned command lifetimes, without a shell;
//! live-process facts and the one advisory file lock ([`lock::FileLock`]).

pub mod deadline;
pub mod ending;
pub mod foreground;
pub mod grace;
mod group;
pub mod heap;
#[allow(
    unsafe_code,
    reason = "adopts the socket descriptor systemd passes and clears its variables"
)]
pub mod launch_handoff;
#[cfg(all(target_os = "linux", feature = "linux-socket"))]
pub mod linux_socket;
#[cfg(unix)]
pub mod lock;
pub mod owned;
#[cfg(unix)]
pub mod proc;
pub mod program;
pub mod stub;
pub use program::{Program, Stream};
pub use stub::{Parent, route};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

mod cancellation;
mod notification;
pub use cancellation::{
    Cancelled, check_cancelled, cleanup, cleanup_deadline, is_cancelled, sleep,
};
pub use notification::{CancellationNotification, notify_on_cancel};
use std::{
    io::Read,
    process::Output,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

fn cancellation() -> &'static Arc<AtomicBool> {
    static CANCELLED: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    CANCELLED.get_or_init(|| Arc::new(AtomicBool::new(false)))
}
pub fn cancellation_requested() -> bool {
    cancellation().load(Ordering::Relaxed) && !cancellation::in_cleanup()
}

pub struct SignalGuard {
    #[cfg(unix)]
    handle: signal_hook::iterator::Handle,
    #[cfg(unix)]
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for SignalGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            self.handle.close();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}
pub fn install_signal_handlers() -> Result<SignalGuard> {
    #[cfg(unix)]
    {
        let mut signals = signal_hook::iterator::Signals::new([
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGTERM,
            // A closed terminal or a killed agent shell: stop the children
            // too instead of leaving their groups running.
            signal_hook::consts::SIGHUP,
        ])?;
        let handle = signals.handle();
        let worker = std::thread::Builder::new()
            .name("cancellation".to_owned())
            .spawn(move || {
                for signal in signals.forever() {
                    if !foreground::cancels_now(signal) {
                        continue;
                    }
                    cancellation().store(true, Ordering::Relaxed);
                    notification::notify();
                }
            })?;
        Ok(SignalGuard {
            handle,
            worker: Some(worker),
        })
    }
    #[cfg(not(unix))]
    Err("host process-group cancellation is unsupported on this host".into())
}

/// The exit code a wrapper returns for its child's `status`: the child's
/// own code, or `128 + signal` for a child a signal ended (on Unix).
pub fn exit_code(status: std::process::ExitStatus) -> std::process::ExitCode {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    let code = status.code().unwrap_or_else(|| {
        #[cfg(unix)]
        {
            128 + status.signal().unwrap_or(1)
        }
        #[cfg(not(unix))]
        {
            1
        }
    });
    std::process::ExitCode::from(code as u8)
}

/// Run `command` to its end: an error unless it exits with success. Its
/// runtime is the caller's to bound; its shutdown is the lowest rung of
/// [`grace`].
pub fn run(parent: Parent, command: &mut Program) -> Result<()> {
    let mut child = owned::Child::spawn(parent, command)?;
    let status = child.wait()?;
    if !status.success() {
        return Err(format!(
            "{} failed with {status}",
            command.get_program().to_string_lossy()
        )
        .into());
    }
    Ok(())
}
/// What a capture read of one of the child's streams: its bytes, and why
/// the reader stopped where it stopped before the stream's end.
#[derive(Debug, Default)]
pub struct StreamRead {
    pub bytes: Vec<u8>,
    /// A read that failed, or the capture abandoned with the stream still
    /// open ([`std::io::ErrorKind::Interrupted`]); none where the reader
    /// read the stream to its end, or the child had no such stream.
    pub stopped: Option<std::io::Error>,
}

/// A capture's answer: the wait's own, and what was read of both streams
/// whatever it was.
#[derive(Debug)]
pub struct Captured {
    pub answer: std::result::Result<ending::Outcome, ending::EndFailed>,
    pub stdout: StreamRead,
    pub stderr: StreamRead,
}

/// A reader of a child's output.
type Reader = std::thread::JoinHandle<StreamRead>;

/// The bytes a reader reads at once.
const CHUNK: usize = 1 << 16;

/// How many reads a reader still makes, without waiting, of what its pipe
/// holds once the capture is abandoned. SOURCE: pipe(7): a holder of the
/// pipe without `CAP_SYS_RESOURCE` can raise its capacity (`F_SETPIPE_SZ`)
/// to `/proc/sys/fs/pipe-max-size`, 1 MiB by default, which 16 reads of
/// [`CHUNK`] take; a holder with `CAP_SYS_RESOURCE` can raise it beyond, and
/// a writer that still runs refills it while it is read. The reads stay
/// bounded either way: where they end before the stream's end, the
/// reader's [`StreamRead::stopped`] says so, and its bytes are what was
/// read.
const LEFT_IN_PIPE_READS: usize = 16;

/// Read `input` to its end on a thread of its own, unless the capture is
/// abandoned first: `abandoned` is readable once the capture's owner let
/// its other end go.
fn drain(
    input: impl Read + std::os::fd::AsFd + Send + 'static,
    abandoned: &std::os::fd::OwnedFd,
) -> std::io::Result<Reader> {
    let abandoned = abandoned.try_clone()?;
    std::thread::Builder::new()
        .name("output".to_owned())
        .spawn(move || read_unless_abandoned(input, &abandoned))
}

/// The bytes of `input` to its end; once `abandoned` is readable, the bytes
/// read until then and what the pipe still holds.
fn read_unless_abandoned(
    mut input: impl Read + std::os::fd::AsFd,
    abandoned: &std::os::fd::OwnedFd,
) -> StreamRead {
    use rustix::event::{PollFd, PollFlags};
    let mut bytes = Vec::new();
    let mut chunk = vec![0_u8; CHUNK];
    loop {
        let mut fds = [
            PollFd::new(&input, PollFlags::IN),
            PollFd::new(abandoned, PollFlags::IN),
        ];
        match rustix::event::poll(&mut fds, None) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => {
                return StreamRead {
                    bytes,
                    stopped: Some(error.into()),
                };
            }
        }
        let [data, abandon] = fds.map(|fd| !fd.revents().is_empty());
        if abandon {
            let stopped = read_what_is_left(&mut input, &mut bytes, &mut chunk);
            return StreamRead { bytes, stopped };
        }
        if data {
            match input.read(&mut chunk) {
                Ok(0) => {
                    return StreamRead {
                        bytes,
                        stopped: None,
                    };
                }
                Ok(length) => bytes.extend(chunk.iter().take(length)),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    return StreamRead {
                        bytes,
                        stopped: Some(error),
                    };
                }
            }
        }
    }
}

/// Read into `bytes` what `input`'s pipe holds now, without waiting, in at
/// most [`LEFT_IN_PIPE_READS`] reads: none where that reached the stream's
/// end, otherwise why the reader stopped before it.
fn read_what_is_left(
    input: &mut (impl Read + std::os::fd::AsFd),
    bytes: &mut Vec<u8>,
    chunk: &mut [u8],
) -> Option<std::io::Error> {
    use rustix::event::{PollFd, PollFlags};
    let now = rustix::time::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    for _ in 0..LEFT_IN_PIPE_READS {
        let mut fds = [PollFd::new(&*input, PollFlags::IN)];
        match rustix::event::poll(&mut fds, Some(&now)) {
            Ok(0) => break,
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Some(error.into()),
        }
        match input.read(chunk) {
            Ok(0) => return None,
            Ok(length) => bytes.extend(chunk.iter().take(length)),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Some(error),
        }
    }
    Some(std::io::Error::new(
        std::io::ErrorKind::Interrupted,
        "the capture was abandoned with the stream open",
    ))
}

/// What `reader` read; nothing for a stream the child does not have.
fn joined(reader: Option<Reader>) -> StreamRead {
    match reader.map(std::thread::JoinHandle::join) {
        Some(Ok(read)) => read,
        Some(Err(_)) => StreamRead {
            bytes: Vec::new(),
            stopped: Some(std::io::Error::other("the output reader panicked")),
        },
        None => StreamRead::default(),
    }
}

/// A capture whose child could not be ended: the end's failure, which keeps
/// the leader's status where its exit by itself was read
/// ([`ending::EndFailed::exited`]), and what each reader had read when it
/// was abandoned, with why it stopped where its stream had not ended.
#[derive(Debug)]
pub struct CaptureFailed {
    failed: ending::EndFailed,
    stdout: StreamRead,
    stderr: StreamRead,
}

impl CaptureFailed {
    /// The end's failure.
    pub fn end_failed(&self) -> &ending::EndFailed {
        &self.failed
    }

    /// What was read of standard output before the reader was abandoned.
    pub fn stdout(&self) -> &StreamRead {
        &self.stdout
    }

    /// What was read of standard error before the reader was abandoned.
    pub fn stderr(&self) -> &StreamRead {
        &self.stderr
    }
}

impl std::fmt::Display for CaptureFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}; the output read before it is kept ({} bytes of stdout, {} of stderr)",
            self.failed,
            self.stdout.bytes.len(),
            self.stderr.bytes.len()
        )
    }
}

impl std::error::Error for CaptureFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.failed)
    }
}

/// A capture whose child's exit was answered and one of whose streams was
/// not read to its end: the leader's status, and what each reader read,
/// with why it stopped.
#[derive(Debug)]
pub struct OutputCut {
    status: std::process::ExitStatus,
    stdout: StreamRead,
    stderr: StreamRead,
}

impl OutputCut {
    /// The leader's status, which the wait answered.
    pub fn status(&self) -> std::process::ExitStatus {
        self.status
    }

    /// What was read of standard output.
    pub fn stdout(&self) -> &StreamRead {
        &self.stdout
    }

    /// What was read of standard error.
    pub fn stderr(&self) -> &StreamRead {
        &self.stderr
    }

    /// Why the first stream that was not read to its end stopped.
    fn stopped(&self) -> Option<&std::io::Error> {
        self.stdout
            .stopped
            .as_ref()
            .or(self.stderr.stopped.as_ref())
    }
}

impl std::fmt::Display for OutputCut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the child exited with {}, and its output was not read to its end",
            self.status
        )?;
        match self.stopped() {
            Some(stopped) => write!(f, ": {stopped}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for OutputCut {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.stopped()
            .map(|stopped| stopped as &(dyn std::error::Error + 'static))
    }
}

/// Capture noninteractive probes: close stdin and drain both output streams.
pub fn capture(parent: Parent, command: &mut Program) -> Result<Output> {
    command
        .stdin(Stream::null())
        .stdout(Stream::piped())
        .stderr(Stream::piped());
    let output =
        owned::Child::spawn(parent, command)?.wait_with_output_until(deadline::Deadline::never())?;
    if !output.status.success() {
        return Err(format!(
            "{} failed with {}:\n{}",
            command.get_program().to_string_lossy(),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(output)
}

/// Capture a command without interpreting its exit status or printing
/// arguments, waiting up to `wait` from its start.
pub fn output(parent: Parent, command: &mut Program, wait: std::time::Duration) -> Result<Output> {
    command
        .stdin(Stream::null())
        .stdout(Stream::piped())
        .stderr(Stream::piped());
    // The wait starts where the child's readers have started, as the
    // deadline is read in `collect_output`.
    collect_output(owned::Child::spawn(parent, command)?, || {
        deadline::Deadline::after(std::time::Instant::now(), wait)
    })
}

/// Close `child`'s stdin, drain both its output streams and wait until the
/// deadline `until` answers once the readers run; an error only where a
/// reader could not start. A wait that did not answer the child's exit (a
/// deadline, a cancellation, a failed end) abandons the readers, which
/// read what their pipes hold and answer at once: the group's members may
/// still hold the pipes.
pub(crate) fn capture_until(
    mut child: owned::Child,
    until: impl FnOnce() -> deadline::Deadline,
) -> Result<Captured> {
    drop(child.stdin.take());
    // The readers' copies of the read end become readable when `abandon`
    // goes.
    let (abandoned, abandon) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
    let stdout = child
        .take_stdout()
        .map(|stdout| drain(stdout, &abandoned))
        .transpose();
    let stderr = match &stdout {
        Ok(_) => child
            .take_stderr()
            .map(|stderr| drain(stderr, &abandoned))
            .transpose(),
        Err(_) => Ok(None),
    };
    drop(abandoned);
    let (stdout, stderr) = match (stdout, stderr) {
        (Ok(stdout), Ok(stderr)) => (stdout, stderr),
        // A reader that could not start: the child is left to its last
        // resort and the reader that started is abandoned.
        (Err(error), _) => return Err(error.into()),
        (Ok(stdout), Err(error)) => {
            drop(abandon);
            drop(joined(stdout));
            return Err(error.into());
        }
    };
    let answer = child.wait_or_end(until());
    let (stdout, stderr) = match answer {
        Ok(ending::Outcome::Exited(_) | ending::Outcome::EndedBefore(_)) => {
            let read = (joined(stdout), joined(stderr));
            drop(abandon);
            read
        }
        Ok(ending::Outcome::DeadlinePassed(_) | ending::Outcome::Cancelled(_)) | Err(_) => {
            drop(abandon);
            (joined(stdout), joined(stderr))
        }
    };
    Ok(Captured {
        answer,
        stdout,
        stderr,
    })
}

/// [`capture_until`] as an output: [`output_of`] its capture.
pub(crate) fn collect_output(
    child: owned::Child,
    until: impl FnOnce() -> deadline::Deadline,
) -> Result<Output> {
    output_of(capture_until(child, until)?)
}

/// A capture as an output: the child's status and both streams whole. A
/// passed deadline is [`owned::DeadlineExceeded`], a cancellation
/// [`Cancelled`], an end that failed [`CaptureFailed`] with what was read,
/// and an answered exit whose stream was not read to its end [`OutputCut`]
/// with the status.
fn output_of(captured: Captured) -> Result<Output> {
    let Captured {
        answer,
        stdout,
        stderr,
    } = captured;
    let status = match answer {
        Ok(ending::Outcome::Exited(status)) => status,
        Ok(ending::Outcome::EndedBefore(ending)) => ending.status(),
        Ok(ending::Outcome::DeadlinePassed(_)) => return Err(owned::DeadlineExceeded.into()),
        Ok(ending::Outcome::Cancelled(_)) => return Err(Cancelled.into()),
        Err(failed) => {
            return Err(CaptureFailed {
                failed,
                stdout,
                stderr,
            }
            .into());
        }
    };
    if stdout.stopped.is_some() || stderr.stopped.is_some() {
        return Err(OutputCut {
            status,
            stdout,
            stderr,
        }
        .into());
    }
    Ok(Output {
        status,
        stdout: stdout.bytes,
        stderr: stderr.bytes,
    })
}

impl Program {
    /// The bounded, cancellable equivalent of `Command`'s blocking output.
    /// Long builds and captures should use an explicit workload-derived
    /// timeout.
    pub fn supervised_output(&mut self, parent: Parent) -> Result<Output> {
        output(parent, self, std::time::Duration::from_secs(120))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt as _;

    /// A capture of a leader that exited with `code`, its stdout read to
    /// its end and its stderr stopped by `stopped`.
    fn exited_with_stderr_stopped(code: i32, stopped: std::io::Error) -> Captured {
        Captured {
            answer: Ok(ending::Outcome::Exited(std::process::ExitStatus::from_raw(
                code << 8,
            ))),
            stdout: StreamRead {
                bytes: b"out\n".to_vec(),
                stopped: None,
            },
            stderr: StreamRead {
                bytes: b"half".to_vec(),
                stopped: Some(stopped),
            },
        }
    }

    #[test]
    fn a_stream_not_read_to_its_end_after_the_exit_keeps_the_status_beside_it() {
        let error = output_of(exited_with_stderr_stopped(
            3,
            std::io::Error::from_raw_os_error(libc::EIO),
        ))
        .err()
        .unwrap();
        let cut = error.downcast_ref::<OutputCut>().unwrap();
        assert_eq!(cut.status().code(), Some(3));
        assert_eq!(cut.stdout().bytes, b"out\n");
        assert!(cut.stdout().stopped.is_none());
        assert_eq!(cut.stderr().bytes, b"half");
        assert_eq!(
            cut.stderr()
                .stopped
                .as_ref()
                .and_then(std::io::Error::raw_os_error),
            Some(libc::EIO)
        );
        assert!(std::error::Error::source(cut).is_some());
    }

    #[test]
    fn streams_read_to_their_ends_after_the_exit_are_the_output() {
        let mut captured = exited_with_stderr_stopped(0, std::io::Error::other("unused"));
        captured.stderr.stopped = None;
        let output = output_of(captured).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"half");
    }
}
