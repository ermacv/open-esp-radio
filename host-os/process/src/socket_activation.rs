//! The socket a launcher passed across `exec` (systemd's socket activation).
//!
//! The launcher leaves the socket open at descriptor 3 and names in the
//! environment the process it is for and how many it passed. The variables
//! stay as they are: a child that inherits them reads another process's
//! number in them and takes nothing.
//!
//! SOURCE: systemd, `sd_listen_fds(3)`: `SD_LISTEN_FDS_START` (3),
//! `LISTEN_PID` and `LISTEN_FDS`; a process `LISTEN_PID` does not name was
//! passed none.

use std::{
    os::fd::{FromRawFd as _, OwnedFd, RawFd},
    sync::atomic::{AtomicBool, Ordering},
};

use rustix::io::{FdFlags, fcntl_setfd};

use crate::Result;

/// The first descriptor a launcher passes, and here the only one.
const DESCRIPTOR: RawFd = 3;

/// Linux's `O_CLOEXEC` in the octal flags of `/proc/self/fdinfo`.
///
/// SOURCE: Linux `include/uapi/asm-generic/fcntl.h`; `proc_pid_fdinfo(5)`.
const CLOSE_ON_EXEC: u32 = 0o2_000_000;

static ADOPTED: AtomicBool = AtomicBool::new(false);

/// The one socket the launcher passed to this process; none if it passed
/// none. It closes on any later `exec`.
///
/// # Errors
///
/// The environment names this process and not exactly one descriptor, the
/// descriptor is not one an `exec` left open, or it was taken before.
pub fn activated() -> Result<Option<OwnedFd>> {
    let variable = |name| std::env::var(name).ok();
    if !passed(
        variable("LISTEN_PID").as_deref(),
        variable("LISTEN_FDS").as_deref(),
        std::process::id(),
    )? {
        return Ok(None);
    }
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{DESCRIPTOR}"))
        .map_err(|error| format!("no descriptor {DESCRIPTOR} was passed: {error}"))?;
    if !left_open_by_exec(&info) {
        return Err(format!("descriptor {DESCRIPTOR} is this process's own").into());
    }
    // ORDERING: AcqRel, stronger than it needs: one swap alone answers `false`, and nothing is
    // published with it.
    if ADOPTED.swap(true, Ordering::AcqRel) {
        return Err("the passed socket was already taken".into());
    }
    // SAFETY: the descriptor is open and does not close on `exec`, so this
    // process did not open it: the standard library and rustix open every
    // descriptor close-on-exec. It was open when the program started, and the
    // launcher's variables name this process as its owner. `ADOPTED` admits
    // one caller, and no other code of the process names the number.
    let socket = unsafe { OwnedFd::from_raw_fd(DESCRIPTOR) };
    fcntl_setfd(&socket, FdFlags::CLOEXEC)?;
    Ok(Some(socket))
}

/// Whether the launcher's variables pass process `own` its one descriptor.
fn passed(process: Option<&str>, descriptors: Option<&str>, own: u32) -> Result<bool> {
    let Some(process) = process else {
        return Ok(false);
    };
    if process.parse() != Ok(own) {
        return Ok(false);
    }
    match descriptors {
        Some("1") => Ok(true),
        other => Err(format!(
            "the launcher must pass exactly one socket (LISTEN_FDS=1), not {other:?}"
        )
        .into()),
    }
}

/// Whether the descriptor whose `/proc/self/fdinfo` is `info` survives an
/// `exec`, as one passed by a launcher does.
fn left_open_by_exec(info: &str) -> bool {
    info.lines()
        .find_map(|line| line.strip_prefix("flags:"))
        .and_then(|flags| u32::from_str_radix(flags.trim(), 8).ok())
        .is_some_and(|flags| flags & CLOSE_ON_EXEC == 0)
}

#[cfg(test)]
mod tests {
    use super::{left_open_by_exec, passed};

    #[test]
    fn one_socket_is_passed_to_the_process_the_launcher_names() {
        assert!(passed(Some("42"), Some("1"), 42).unwrap());
        for (process, descriptors) in [(None, None), (None, Some("1")), (Some("41"), Some("1"))] {
            assert!(!passed(process, descriptors, 42).unwrap(), "{process:?}");
        }
        for descriptors in [None, Some("0"), Some("2"), Some("x")] {
            passed(Some("42"), descriptors, 42).expect_err("not exactly one");
        }
    }

    #[test]
    fn a_descriptor_this_process_opened_is_not_a_passed_one() {
        let info = |flags: &str| format!("pos:\t0\nflags:\t{flags}\nmnt_id:\t15\nino:\t7\n");
        assert!(left_open_by_exec(&info("02")));
        assert!(left_open_by_exec(&info("04002")));
        assert!(!left_open_by_exec(&info("02000002")));
        assert!(!left_open_by_exec("pos:\t0\n"));
        assert!(!left_open_by_exec(&info("9")));
    }
}
