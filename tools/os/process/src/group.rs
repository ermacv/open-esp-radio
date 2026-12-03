//! A child's process group, ended by the leader's parent: the one piece both
//! parents run. The stub runs it for a tool's child; under the test owner
//! ([`crate::stub::Parent::test_owner`]) the owner runs it in its own
//! process.
//!
//! The parent observes the leader's exit without reaping it (`waitid` with
//! `WNOWAIT` on the leader's pidfd), so the group's identifier stays the
//! child's while what is left of the group is signalled, and reaps the
//! leader last.

use crate::{deadline::Bound, ending::EndFailed};
use rustix::{
    fd::{AsFd, BorrowedFd, OwnedFd},
    process::{Pid, PidfdFlags, Signal, WaitId, WaitIdOptions, WaitIdStatus},
};
use std::{
    process::ExitStatus,
    time::{Duration, Instant},
};

/// How often a grace or a settle looks at the group again: no event tells
/// the parent that a member it is not the parent of has exited.
const POLL: Duration = Duration::from_millis(10);

/// How long a killed group's processes are given to be gone before the end
/// answers. SIGKILL cannot be ignored; a process in an uninterruptible
/// sleep ends when that sleep does.
const KILLED_SETTLE: Duration = Duration::from_secs(1);

/// How the parent ended a group; the owner names the grace of a kill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The leader had exited by itself before the end began.
    ExitedBefore(ExitStatus),
    /// SIGTERM, and the group was gone within the grace.
    WithinGrace(ExitStatus),
    /// The grace passed and the group was killed.
    Killed(ExitStatus),
}

/// A running group: its leader, the parent's child, and the leader's
/// pidfd, which is readable once the leader has exited.
pub(crate) struct Group {
    leader: std::process::Child,
    pid: Pid,
    pidfd: OwnedFd,
}

impl Group {
    /// Start `command` as the leader of a process group of its own. A
    /// leader whose pidfd cannot be had is killed and reaped, and the start
    /// answers the error: no group is left running.
    pub(crate) fn start(command: &mut std::process::Command) -> std::io::Result<Self> {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        let mut leader = command.spawn()?;
        let pid = Pid::from_child(&leader);
        // The leader is unreaped: its pid is its own until it is reaped.
        match rustix::process::pidfd_open(pid, PidfdFlags::empty()) {
            Ok(pidfd) => Ok(Self { leader, pid, pidfd }),
            Err(error) => {
                let _ = rustix::process::kill_process_group(pid, Signal::KILL);
                let _ = leader.wait();
                Err(error.into())
            }
        }
    }

    /// The leader's standard streams, as `std` made them.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn leader(&mut self) -> &mut std::process::Child {
        &mut self.leader
    }

    /// The leader's identifier, which is its group's.
    pub(crate) fn pid(&self) -> Pid {
        self.pid
    }

    /// The leader's pidfd: readable once the leader has exited.
    pub(crate) fn pidfd(&self) -> BorrowedFd<'_> {
        self.pidfd.as_fd()
    }

    /// The leader's exit, observed without reaping it.
    pub(crate) fn leader_exit(&self) -> std::io::Result<Option<ExitStatus>> {
        loop {
            match rustix::process::waitid(
                WaitId::PidFd(self.pidfd.as_fd()),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG,
            ) {
                Ok(status) => return Ok(status.as_ref().and_then(exit_status)),
                Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Signal the group. A group with no process left to signal is not a
    /// failure: while the leader is unreaped the group's identifier is ours.
    fn signal(&self, signal: Signal) -> std::io::Result<()> {
        match rustix::process::kill_process_group(self.pid, signal) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Whether the leader has exited and no other process runs in its
    /// group, `others` answering for the group's other members.
    fn gone(
        &self,
        exited: Option<ExitStatus>,
        others: &impl Fn(u32) -> std::io::Result<bool>,
    ) -> Result<bool, Unseen> {
        let leader = match exited {
            Some(_) => true,
            None => self.leader_exit().map_err(Unseen::Leader)?.is_some(),
        };
        let leader_raw = self.pid.as_raw_nonzero().get().unsigned_abs();
        Ok(leader && !others(leader_raw).map_err(Unseen::Members)?)
    }

    /// End what is left of the group, the leader unreaped: SIGTERM, `grace`,
    /// SIGKILL; then reap the leader. `exited` is the leader's status where
    /// its parent has read its exit by itself; otherwise the end reads it
    /// first, so that an end which crosses the leader's own exit answers
    /// that it had exited.
    pub(crate) fn end(
        &mut self,
        exited: Option<ExitStatus>,
        grace: Duration,
    ) -> Result<Ended, EndFailed> {
        self.end_listing(exited, grace, crate::proc::group_has_others)
    }

    /// [`Self::end`], `others` listing the group's members other than the
    /// leader.
    pub(crate) fn end_listing(
        &mut self,
        exited: Option<ExitStatus>,
        grace: Duration,
        others: impl Fn(u32) -> std::io::Result<bool>,
    ) -> Result<Ended, EndFailed> {
        let exited = match exited {
            Some(status) => Some(status),
            // Nothing is signalled before the leader is known unreaped.
            None => self.leader_exit().map_err(EndFailed::group)?,
        };
        self.end_after(exited, grace, &others)
            .map_err(|error| EndFailed::group(error).after_exit(exited))
    }

    fn end_after(
        &mut self,
        exited: Option<ExitStatus>,
        grace: Duration,
        others: &impl Fn(u32) -> std::io::Result<bool>,
    ) -> std::io::Result<Ended> {
        self.signal(Signal::TERM)?;
        let bound = Bound::after(Instant::now(), grace);
        let within = loop {
            match self.gone(exited, others) {
                Ok(true) => break Ok(true),
                Ok(false) if bound.has_passed(Instant::now()) => break Ok(false),
                Ok(false) => std::thread::sleep(POLL),
                // The leader is unreaped: the kill below needs no listing.
                Err(Unseen::Members(error)) => break Err(error),
                // Whether the group's identifier is still ours is not known:
                // nothing more is signalled.
                Err(Unseen::Leader(error)) => return Err(error),
            }
        };
        // SIGKILL on every path that knows the leader unreaped, while the
        // group's identifier is still ours. After "gone" it reaches nobody,
        // unless the listing of `/proc` missed a member: the listing is not
        // one moment, and a member that forks and exits while it is read can
        // leave a child it never sees. `within` decides only the answer and
        // the settle.
        self.signal(Signal::KILL)?;
        // A listing that failed during the grace: the group has had its
        // SIGKILL, and the leader is left unreaped, as the failure says.
        let within = within?;
        if !within {
            let settle = Bound::after(Instant::now(), KILLED_SETTLE);
            loop {
                match self.gone(exited, others) {
                    Ok(true) => break,
                    Ok(false) if settle.has_passed(Instant::now()) => break,
                    Ok(false) => std::thread::sleep(POLL),
                    Err(Unseen::Members(error) | Unseen::Leader(error)) => return Err(error),
                }
            }
        }
        let status = self.leader.wait()?;
        Ok(match (exited, within) {
            (Some(_), _) => Ended::ExitedBefore(status),
            (None, true) => Ended::WithinGrace(status),
            (None, false) => Ended::Killed(status),
        })
    }

    /// The last resort: SIGKILL to the group, the leader unreaped, then
    /// reap the leader.
    pub(crate) fn kill(&mut self) -> Result<ExitStatus, EndFailed> {
        self.signal(Signal::KILL).map_err(EndFailed::group)?;
        self.leader.wait().map_err(EndFailed::group)
    }
}

/// What a look at the group could not read.
enum Unseen {
    /// The leader's exit: whether its identifier is still the group's is
    /// not known.
    Leader(std::io::Error),
    /// The group's other members; the leader is unreaped.
    Members(std::io::Error),
}

/// The status of an exit `waitid` reported, in the form `waitpid` gives it.
/// A report of no exit (a stop or a continue, which `EXITED` alone does not
/// ask for) is none.
pub(crate) fn exit_status(status: &WaitIdStatus) -> Option<ExitStatus> {
    use std::os::unix::process::ExitStatusExt;
    /// The bit `waitpid` sets beside the signal of a process that dumped core.
    const CORE_DUMPED: i32 = 0x80;
    let raw = match (status.exit_status(), status.terminating_signal()) {
        (Some(code), _) => (code & 0xff).wrapping_shl(8),
        (None, Some(signal)) if status.dumped() => signal | CORE_DUMPED,
        (None, Some(signal)) => signal,
        (None, None) => return None,
    };
    Some(ExitStatus::from_raw(raw))
}
