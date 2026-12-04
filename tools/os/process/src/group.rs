//! A child's process group, ended by the leader's parent: the one piece both
//! parents run. The stub runs it for a tool's child; under the test owner
//! ([`crate::stub::Parent::test_owner`]) the owner runs it in its own
//! process.
//!
//! The parent observes the leader's exit without reaping it (`waitid` with
//! `WNOWAIT` on the leader's pidfd), so the group's identifier stays the
//! child's while what is left of the group is signalled, and reaps the
//! leader last.

use crate::{
    deadline::Bound,
    ending::{EndFailed, Unlisted},
};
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
    /// The last listing of the group's members failed with `unlisted`: the
    /// grace was kept to its bound and the group was killed.
    Unseen {
        status: ExitStatus,
        exited_before: bool,
        unlisted: Unlisted,
    },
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

    /// What a look at the group sees, `others` answering for the group's
    /// other members; an error where the leader's exit cannot be read.
    fn look(
        &self,
        exited: Option<ExitStatus>,
        others: &impl Fn(u32) -> std::io::Result<bool>,
    ) -> std::io::Result<Look> {
        let leader = match exited {
            Some(_) => true,
            None => self.leader_exit()?.is_some(),
        };
        if !leader {
            return Ok(Look::Leader);
        }
        let leader_raw = self.pid.as_raw_nonzero().get().unsigned_abs();
        Ok(match others(leader_raw) {
            Ok(false) => Look::Gone,
            Ok(true) => Look::Members,
            Err(error) => Look::Unlisted(Unlisted::of(&error)),
        })
    }

    /// Look at the group until it is gone or `bound` has passed; whether it
    /// went. A listing that fails is no end of the wait: the leader is
    /// still watched and the bound is time. `unlisted` is the failure of
    /// the last listing, none once one succeeds.
    fn wait_gone(
        &self,
        exited: Option<ExitStatus>,
        others: &impl Fn(u32) -> std::io::Result<bool>,
        bound: Bound,
        unlisted: &mut Option<Unlisted>,
    ) -> std::io::Result<bool> {
        loop {
            match self.look(exited, others)? {
                Look::Gone => {
                    *unlisted = None;
                    return Ok(true);
                }
                Look::Leader => {}
                Look::Members => *unlisted = None,
                Look::Unlisted(failed) => *unlisted = Some(failed),
            }
            if bound.has_passed(Instant::now()) {
                return Ok(false);
            }
            std::thread::sleep(POLL);
        }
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
        let mut unlisted = None;
        // A leader whose exit cannot be read: whether the group's identifier
        // is still ours is not known, and nothing more is signalled.
        let within = self.wait_gone(
            exited,
            others,
            Bound::after(Instant::now(), grace),
            &mut unlisted,
        )?;
        // SIGKILL on every path that knows the leader unreaped, while the
        // group's identifier is still ours. After "gone" it reaches nobody,
        // unless the listing of `/proc` missed a member: the listing is not
        // one moment, and a member that forks and exits while it is read can
        // leave a child it never sees. `within` decides only the answer and
        // the settle.
        self.signal(Signal::KILL)?;
        if !within {
            // What the grace's last listing could not see stays the answer's;
            // the settle's own failure is named where the grace had none.
            let mut settled = None;
            self.wait_gone(
                exited,
                others,
                Bound::after(Instant::now(), KILLED_SETTLE),
                &mut settled,
            )?;
            unlisted = unlisted.or(settled);
        }
        let status = self.leader.wait()?;
        Ok(match (exited, within, unlisted) {
            (Some(_), true, _) | (Some(_), false, None) => Ended::ExitedBefore(status),
            (None, true, _) => Ended::WithinGrace(status),
            (None, false, None) => Ended::Killed(status),
            (exited, false, Some(unlisted)) => Ended::Unseen {
                status,
                exited_before: exited.is_some(),
                unlisted,
            },
        })
    }

    /// The last resort: SIGKILL to the group, the leader unreaped, then
    /// reap the leader.
    pub(crate) fn kill(&mut self) -> Result<ExitStatus, EndFailed> {
        self.signal(Signal::KILL).map_err(EndFailed::group)?;
        self.leader.wait().map_err(EndFailed::group)
    }
}

/// What a look at the group saw.
enum Look {
    /// The leader has exited and no other member runs.
    Gone,
    /// The leader runs; the members were not listed.
    Leader,
    /// The leader has exited and another member runs.
    Members,
    /// The leader has exited and the members could not be listed.
    Unlisted(Unlisted),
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
