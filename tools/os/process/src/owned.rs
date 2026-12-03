//! A Unix process group owns the command and its ordinary descendants.
//!
//! This is lifecycle cleanup, not a resource limit or a sandbox for processes
//! that deliberately move to another process group or session.
//!
//! The owner ends its child by one of two answering ends: [`Child::wait_or_end`]
//! waits for the child's own exit up to a deadline, [`Child::stop`] ends it
//! now. Both observe the leader's exit without reaping it (`waitid` with
//! `WNOWAIT`), so the group's identifier stays the child's while what is left
//! of the group is signalled, and reap the leader last. The destructor is the
//! last resort: it runs the stop and drops its answer.

use crate::{
    Result,
    deadline::{Bound, Deadline},
    ending::{EndFailed, Ending, Outcome},
    grace::{self, Grace},
};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, WaitIdStatus};
use std::{
    process::{ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Output},
    time::{Duration, Instant},
};

/// How often a wait or a grace looks at the group again.
const POLL: Duration = Duration::from_millis(10);

/// How long a killed group's processes are given to be gone before the
/// stop answers. SIGKILL cannot be ignored; a process in an uninterruptible
/// sleep ends when that sleep does.
const KILLED_SETTLE: Duration = Duration::from_secs(1);

/// Whether the child runs, or how it was ended.
#[derive(Clone, Copy)]
enum Life {
    Running,
    Ended(Ending),
}

pub struct Child {
    child: std::process::Child,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    interruptible: bool,
    deadline: Deadline,
    /// The leader, whose identifier is its group's.
    leader: Pid,
    /// Whether the guardian holds a registration of the group for this child.
    guarded: bool,
    life: Life,
    grace: Grace,
}
impl Child {
    /// Spawn a program with nothing of its own to end
    /// ([`grace::NOTHING_TO_RELEASE`]).
    pub fn spawn(command: &mut Command) -> Result<Self> {
        Self::spawn_with_grace(command, grace::NOTHING_TO_RELEASE)
    }
    /// Spawn a program that is given `grace` between SIGTERM and SIGKILL
    /// by every end of this child.
    pub fn spawn_with_grace(command: &mut Command, grace: Grace) -> Result<Self> {
        use std::os::unix::process::CommandExt;
        super::check_cancelled()?;
        super::context::prepare(command);
        command.process_group(0);
        let mut child = command.spawn()?;
        let leader = Pid::from_child(&child);
        let registered = super::guardian::register(leader.as_raw_nonzero().get());
        let owned = Self {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child,
            interruptible: !super::cancellation::in_cleanup(),
            deadline: super::cancellation::cleanup_deadline()
                .map_or_else(Deadline::never, Deadline::from),
            leader,
            guarded: registered.is_ok(),
            life: Life::Running,
            grace,
        };
        // A group the guardian does not track would outlive a lost
        // owner: dropping `owned` stops it before the error returns.
        registered.map(|()| owned)
    }
    /// Bound the remaining lifetime, including work before the caller waits.
    /// A cleanup scope's earlier deadline always takes precedence.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.deadline = self
            .deadline
            .sooner(Deadline::after(Instant::now(), timeout));
        self
    }
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }
    pub fn wait(&mut self) -> Result<ExitStatus> {
        self.wait_until(Deadline::never())
    }
    /// Wait for the child's exit until `deadline`, or the sooner one this
    /// child carries ([`Self::with_timeout`], a cleanup scope's bound). A
    /// passed deadline is [`DeadlineExceeded`], a cancellation
    /// [`crate::Cancelled`]; the group is ended in both.
    pub fn wait_until(&mut self, deadline: Deadline) -> Result<ExitStatus> {
        match self.wait_or_end(deadline)? {
            Outcome::Exited(status) => Ok(status),
            Outcome::EndedBefore(ending) => Ok(ending.status()),
            Outcome::DeadlinePassed(_) => Err(DeadlineExceeded.into()),
            Outcome::Cancelled(_) => Err(super::Cancelled.into()),
        }
    }
    /// The answering wait: wait for the leader's own exit until `deadline`
    /// (or the sooner one this child carries), then end what is left of its
    /// group. A passed deadline or a cancellation of the tool ends the group
    /// with the stop and answers how that went.
    pub fn wait_or_end(&mut self, deadline: Deadline) -> std::result::Result<Outcome, EndFailed> {
        if let Life::Ended(ending) = self.life {
            return Ok(Outcome::EndedBefore(ending));
        }
        let deadline = deadline.sooner(self.deadline);
        loop {
            if self.interruptible && super::cancellation_requested() {
                return self.stop().map(Outcome::Cancelled);
            }
            if deadline.has_passed(Instant::now()) {
                return self.stop().map(Outcome::DeadlinePassed);
            }
            if let Some(status) = self.leader_exit().map_err(EndFailed::group)? {
                self.end_group(Some(status))?;
                return Ok(Outcome::Exited(status));
            }
            std::thread::sleep(POLL);
        }
    }
    /// Whether the leader has exited, without reaping it: after it answered
    /// `Some`, the owner still calls [`Self::stop`], which ends what is left
    /// of the group and returns the status.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        match self.life {
            Life::Ended(ending) => Ok(Some(ending.status())),
            Life::Running => self.leader_exit(),
        }
    }
    /// The answering stop: end the group now, SIGTERM, the grace named at
    /// the spawn, then SIGKILL, and reap the leader last. A second stop
    /// answers what the first did.
    pub fn stop(&mut self) -> std::result::Result<Ending, EndFailed> {
        if let Life::Ended(ending) = self.life {
            return Ok(ending);
        }
        let exited = self.leader_exit().map_err(EndFailed::group)?;
        self.end_group(exited)
    }
    /// Close stdin, drain both output streams and wait until `deadline`.
    pub fn wait_with_output_until(self, deadline: Deadline) -> Result<Output> {
        super::collect_output(self, || deadline)
    }
    /// The leader's exit, observed without reaping it.
    fn leader_exit(&self) -> std::io::Result<Option<ExitStatus>> {
        loop {
            match rustix::process::waitid(
                WaitId::Pid(self.leader),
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
    fn signal(&self, signal: Signal) -> std::result::Result<(), EndFailed> {
        match rustix::process::kill_process_group(self.leader, signal) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(error) => Err(EndFailed::group(error)),
        }
    }
    /// Whether the leader has exited and no other process runs in its group.
    fn group_gone(&self, exited: Option<ExitStatus>) -> std::result::Result<bool, EndFailed> {
        let leader = match exited {
            Some(_) => true,
            None => self.leader_exit().map_err(EndFailed::group)?.is_some(),
        };
        let leader_raw = self.leader.as_raw_nonzero().get().unsigned_abs();
        Ok(leader && !super::proc::group_has_others(leader_raw).map_err(EndFailed::group)?)
    }
    /// End what is left of the group, the leader unreaped: SIGTERM, the
    /// grace, SIGKILL; then reap the leader. `exited` is the leader's status
    /// where it had exited by itself before this end.
    fn end_group(&mut self, exited: Option<ExitStatus>) -> std::result::Result<Ending, EndFailed> {
        self.signal(Signal::TERM)?;
        let grace = Bound::after(Instant::now(), self.grace.duration());
        let within = loop {
            if self.group_gone(exited)? {
                break true;
            }
            if grace.has_passed(Instant::now()) {
                break false;
            }
            std::thread::sleep(POLL);
        };
        // SIGKILL on both paths, while the leader is unreaped and the group's
        // identifier is still ours. After "gone" it reaches nobody, unless the
        // listing of `/proc` missed a member: the listing is not one moment,
        // and a member that forks and exits while it is read can leave a
        // child it never sees. `within` decides only the answer and the
        // settle.
        self.signal(Signal::KILL)?;
        if !within {
            let settle = Bound::after(Instant::now(), KILLED_SETTLE);
            while !self.group_gone(exited)? && !settle.has_passed(Instant::now()) {
                std::thread::sleep(POLL);
            }
        }
        if self.guarded {
            super::guardian::unregister(self.leader.as_raw_nonzero().get());
            self.guarded = false;
        }
        let status = self.child.wait().map_err(EndFailed::group)?;
        let ending = match (exited, within) {
            (Some(_), _) => Ending::ExitedBefore(status),
            (None, true) => Ending::WithinGrace(status),
            (None, false) => Ending::Killed {
                status,
                grace: self.grace,
            },
        };
        self.life = Life::Ended(ending);
        Ok(ending)
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// The status of an exit `waitid` reported, in the form `waitpid` gives it.
/// A report of no exit (a stop or a continue, which `EXITED` alone does not
/// ask for) is none.
fn exit_status(status: &WaitIdStatus) -> Option<ExitStatus> {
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

#[derive(Debug)]
pub struct DeadlineExceeded;
impl std::fmt::Display for DeadlineExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("subprocess exceeded its deadline")
    }
}
impl std::error::Error for DeadlineExceeded {}

#[cfg(test)]
mod tests;
