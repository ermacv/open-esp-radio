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

pub mod context;
pub mod deadline;
pub mod ending;
pub mod foreground;
pub mod grace;
#[allow(
    unsafe_code,
    reason = "adopts the inherited lease descriptor and clears its variable"
)]
pub mod launch_handoff;
#[cfg(all(target_os = "linux", feature = "linux-socket"))]
pub mod linux_socket;
pub use context::{Context, command};
mod group;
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
/// What a reader of a child's output answers.
type Reader = std::thread::JoinHandle<std::io::Result<Vec<u8>>>;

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

/// The bytes of `input` to its end; an error once `abandoned` is readable.
fn read_unless_abandoned(
    mut input: impl Read + std::os::fd::AsFd,
    abandoned: &std::os::fd::OwnedFd,
) -> std::io::Result<Vec<u8>> {
    use rustix::event::{PollFd, PollFlags};
    let mut bytes = Vec::new();
    let mut chunk = vec![0_u8; 1 << 16];
    loop {
        let mut fds = [
            PollFd::new(&input, PollFlags::IN),
            PollFd::new(abandoned, PollFlags::IN),
        ];
        match rustix::event::poll(&mut fds, None) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let [data, abandon] = fds.map(|fd| !fd.revents().is_empty());
        if abandon {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "the capture was abandoned",
            ));
        }
        if data {
            match input.read(&mut chunk) {
                Ok(0) => return Ok(bytes),
                Ok(length) => bytes.extend(chunk.iter().take(length)),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn collect(handle: Reader) -> Result<Vec<u8>> {
    Ok(handle
        .join()
        .map_err(|_| "subprocess output reader panicked")??)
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
/// deadline `until` answers once the readers run. A wait that fails
/// abandons the readers, which answer at once: the group's members may
/// still hold the pipes.
pub(crate) fn collect_output(
    mut child: owned::Child,
    until: impl FnOnce() -> deadline::Deadline,
) -> Result<Output> {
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
            if let Some(reader) = stdout {
                let _ = reader.join();
            }
            return Err(error.into());
        }
    };
    let status = match child.wait_until(until()) {
        Ok(status) => status,
        Err(error) => {
            drop(abandon);
            for reader in [stdout, stderr].into_iter().flatten() {
                let _ = reader.join();
            }
            return Err(error);
        }
    };
    let stdout = stdout.map(collect).transpose();
    let stderr = stderr.map(collect).transpose();
    drop(abandon);
    Ok(Output {
        status,
        stdout: stdout?.unwrap_or_default(),
        stderr: stderr?.unwrap_or_default(),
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
