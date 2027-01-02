//! The service process: one per host. Its systemd user units (`cargo stand
//! install`) run it: `oer-lab.socket` holds the stand model's socket
//! (`paths::socket`) and hands it over, so a client that connects while the
//! service restarts waits for it, and `oer-lab.service` runs it. A lock in
//! the stand's
//! directory keeps a second instance out. Started by hand, without a socket
//! handed over, it binds the socket itself.

use std::{os::unix::net::UnixListener, path::PathBuf, sync::Arc, time::SystemTime};

use oer_host_os_process::{
    lock::{FileLock, Mode, Moved},
    socket_activation::activated,
};
use oer_lab_arbiter::Arbiter;

use crate::{service::Service, stand::StandDrivers};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The exit code of the service's own failure: what `main` gives an error
/// of [`serve`] (`ExitCode::FAILURE`).
const FAILED: i32 = 1;

/// The service's wall clock. A clock that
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
fn clock() -> SystemTime {
    match time_or_cause(SystemTime::now()) {
        Ok(time) => time,
        Err(cause) => {
            eprintln!("{cause}");
            #[expect(
                clippy::exit,
                reason = "the stage's task 8 removes it: the service ends through `main`"
            )]
            std::process::exit(FAILED);
        }
    }
}

/// `time`, which the service's records can name, or the line it prints before
/// the process ends.
fn time_or_cause(time: SystemTime) -> std::result::Result<SystemTime, String> {
    oer_host_os_files::unix_millis_at(time)
        .map(|_| time)
        .map_err(|error| format!("lab-service: {error}"))
}

/// Serve the stand until the process ends, as run `run`. `root` holds the
/// files the service reads (`oer_build_chip_profile::service_inputs`): its
/// chip profiles describe the boards. It serves the socket systemd handed
/// over, or its own. It ends with
/// the process: on a stop, or when a client of another run or protocol
/// found it holding nothing ([`Service::retired`]), for that run to start.
pub fn serve(parent: oer_host_os_process::Parent, root: PathBuf, run: String) -> Result<()> {
    let handed = activated()?.map(UnixListener::from);
    let _signals = oer_host_os_process::install_signal_handlers()?;
    let arbiter = Arbiter::open(Arc::new(oer_host_os_files::Host))?;
    let instance = FileLock::try_acquire(
        &arbiter.directory().join("service.lock"),
        Mode::Exclusive,
        Moved::Variables(&oer_lab_model::paths::ARBITER_VARIABLES),
    )?
    .ok_or("another LAB service runs for this stand")?;
    let socket = oer_lab_model::paths::socket()?;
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
        arbiter.directory().join("phone.json"),
    ));
    // Before `cargo stand init` wrote the stand file the stand has no
    // resource; `Request::Reload` reads it once it exists.
    let resources = crate::service::Drivers::resources(&*drivers)?;
    // A service whose wall clock names no time does not start: the cause
    // leaves through `main` as every other start failure does.
    oer_host_os_files::unix_millis()?;
    // Records name the wall time; a lease and a recovery's deadline are
    // measured in the host's monotonic time.
    let service = Service::open(
        run.clone(),
        arbiter,
        resources,
        (drivers, Arc::new(oer_board_device::hold::Files::open()?)),
        Box::new(clock),
        Arc::new(oer_host_os_clock::HostClock::new()),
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
            if oer_host_os_process::cancellation_requested() {
                eprintln!("lab-service: stopping");
                break;
            }
            if watched.retired() {
                eprintln!("lab-service: run {run} retiring for a client of another run");
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        #[expect(
            clippy::exit,
            reason = "the stage's task 8 removes it: the service ends through `main`"
        )]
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
        let two = std::time::Duration::from_secs(2);
        let named = SystemTime::UNIX_EPOCH + two;
        assert_eq!(time_or_cause(named), Ok(named));
        assert_eq!(
            time_or_cause(SystemTime::UNIX_EPOCH - two),
            Err("lab-service: the wall clock is set 2000 ms before the Unix epoch".to_owned())
        );
    }
}
