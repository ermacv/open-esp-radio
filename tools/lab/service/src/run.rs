//! The service process: one per host. Its systemd user units (`cargo stand
//! install`) run it: `oer-lab.socket` holds the stand model's socket
//! (`paths::socket`) and hands it over, so a client that connects while the
//! service restarts waits for it, and `oer-lab.service` runs it. A lock in
//! the stand's
//! directory keeps a second instance out. Started by hand, without a socket
//! handed over, it binds the socket itself.

use std::{os::unix::net::UnixListener, path::PathBuf, sync::Arc};

use oer_tools_lab_arbiter::Arbiter;
use oer_tools_os_process::{
    launch_handoff::LaunchHandoff,
    lock::{FileLock, Mode, Moved},
};

use crate::{service::Service, stand::StandDrivers};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The listening socket systemd hands over (`sd_listen_fds`): descriptor 3,
/// for the process `LISTEN_PID` names.
const ACTIVATION: LaunchHandoff = LaunchHandoff {
    descriptor: 3,
    marker: "LISTEN_PID",
    environment: &["LISTEN_PID", "LISTEN_FDS", "LISTEN_FDNAMES"],
};

/// The socket systemd handed over, when it handed one.
fn activated() -> Result<Option<UnixListener>> {
    if std::env::var_os(ACTIVATION.marker).is_none() {
        return Ok(None);
    }
    if std::env::var("LISTEN_FDS").as_deref() != Ok("1") {
        return Err("systemd must hand the service exactly one socket (LISTEN_FDS=1)".into());
    }
    let socket = ACTIVATION.adopt(&std::process::id().to_string())?;
    Ok(Some(UnixListener::from(std::os::fd::OwnedFd::from(socket))))
}

/// The exit code of the service's own failure: what `main` gives an error
/// of [`serve`] (`ExitCode::FAILURE`).
const FAILED: i32 = 1;

/// The service's clock: the wall clock's Unix milliseconds. A clock that
/// stops naming a time while the service runs is a failure of the
/// service's own state, not of a request: continuing would store stamps
/// that are wrong, and refusing where a request can be refused while the
/// lease's end, the grant and the tick have no place for it would give one
/// cause two behaviours. So the process ends here with the cause on
/// standard error and the code `main` gives the service's own error, as
/// the watcher thread of [`serve`] ends it on a stop; the next start
/// refuses by the same cause, and a later good start recovers the held
/// leases as abandoned. The exit from whatever thread reads the clock goes
/// with the stage's task 8 (the service's end through `main`).
fn clock() -> u64 {
    match time_or_cause(oer_tools_os_durable::unix_millis()) {
        Ok(unix_millis) => unix_millis,
        Err(cause) => {
            eprintln!("{cause}");
            std::process::exit(FAILED);
        }
    }
}

/// The time the service's clock answers, or the line it prints before the
/// process ends.
fn time_or_cause(
    read: std::result::Result<u64, oer_tools_os_durable::ClockError>,
) -> std::result::Result<u64, String> {
    read.map_err(|error| format!("lab-service: {error}"))
}

/// Serve the stand until the process ends, as run `run`. `root` holds the
/// files the service reads (`oer_tools_chip_profile::service_inputs`): its
/// chip profiles describe the boards. Call it first in `main`, before any
/// thread starts: it takes the socket systemd handed over. It ends with
/// the process: on a stop, or when a client of another run or protocol
/// found it holding nothing ([`Service::retired`]), for that run to start.
pub fn serve(parent: oer_tools_os_process::Parent, root: PathBuf, run: String) -> Result<()> {
    let handed = activated()?;
    let _signals = oer_tools_os_process::install_signal_handlers()?;
    let arbiter = Arbiter::open(Arc::new(oer_tools_os_durable::Host))?;
    let instance = FileLock::try_acquire(
        &arbiter.directory().join("service.lock"),
        Mode::Exclusive,
        Moved::Variables(&oer_tools_lab_model::paths::ARBITER_VARIABLES),
    )?
    .ok_or("another LAB service runs for this stand")?;
    let socket = oer_tools_lab_model::paths::socket()?;
    let listener = match handed {
        Some(listener) => listener,
        None => {
            if let Some(directory) = socket.parent() {
                std::fs::create_dir_all(directory)?;
            }
            // The instance lock is held: a socket file left is a dead
            // service's.
            match std::fs::remove_file(&socket) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into());
                }
                _ => {}
            }
            UnixListener::bind(&socket)?
        }
    };
    let drivers = Arc::new(StandDrivers::new(
        parent,
        arbiter.shared_fs(),
        root,
        arbiter.stand_file().to_owned(),
        arbiter.journal(),
    ));
    // Before `cargo stand init` wrote the stand file the stand has no
    // resource; `Request::Reload` reads it once it exists.
    let resources = crate::service::Drivers::resources(&*drivers)?;
    // A service whose wall clock names no time does not start: the cause
    // leaves through `main` as every other start failure does.
    oer_tools_os_durable::unix_millis()?;
    // Records name the wall time; a recovery's deadline is a span of the
    // host's monotonic time.
    let service = Service::open(
        run.clone(),
        arbiter,
        resources,
        drivers,
        Box::new(clock),
        Arc::new(oer_tools_os_clock::HostClock::new()),
        crate::service::AfterConfirmation::Returns,
    )?;
    eprintln!("lab-service: run {run} serving {}", socket.display());
    // A stop (SIGTERM from systemd) ends the service at once: its state is
    // persisted with every change, and the unit stops what it started. A
    // retired service ends the same way, holding nothing, and the socket
    // starts the run its client published.
    let watched = service.clone();
    std::thread::spawn(move || {
        loop {
            if oer_tools_os_process::cancellation_requested() {
                eprintln!("lab-service: stopping");
                break;
            }
            if watched.retired() {
                eprintln!("lab-service: run {run} retiring for a client of another run");
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        std::process::exit(0);
    });
    service.serve(listener)?;
    if let Some(line) = instance
        .release_beside()
        .report("the service stopped serving")
    {
        eprintln!("lab-service: {line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_answers_its_time_or_the_line_that_ends_the_service() {
        assert_eq!(time_or_cause(Ok(1_700_000_000_000)), Ok(1_700_000_000_000));
        let before =
            oer_tools_os_durable::ClockError::BeforeEpoch(std::time::Duration::from_secs(2));
        assert_eq!(
            time_or_cause(Err(before)),
            Err("lab-service: the wall clock is set 2000 ms before the Unix epoch".to_owned())
        );
    }
}
