//! A child that leads a process group of its own, whose parent is ours.
//!
//! This is lifecycle cleanup, not a resource limit or a sandbox for processes
//! that deliberately move to another process group or session.
//!
//! A child is started by its [`Parent`]: a stub of this binary
//! ([`crate::stub`]), or under the test owner the owner itself. It ends by
//! exactly one of three ends:
//!
//! 1. the answering end, [`Child::wait_or_end`] or [`Child::stop`]: the
//!    parent ends the group (SIGTERM, the grace named at the spawn, SIGKILL,
//!    reap) and the owner is answered how;
//! 2. the last resort, the destructor: one write to the stub, which kills
//!    the group and reaps; no wait, no record;
//! 3. the owner's death: the stub reads the end of its channel and ends the
//!    group with the spawn's grace.

#[cfg(any(test, feature = "test-support"))]
use crate::group::Group;
use crate::{
    Result,
    deadline::{Deadline, Remaining},
    ending::{EndFailed, Ending, Outcome},
    grace::{self, Grace},
    group::Ended,
    program::Program,
    stub::{Answer, Kind, Link, Parent},
};
use std::{
    process::{ChildStderr, ChildStdin, ChildStdout, ExitStatus, Output},
    time::{Duration, Instant},
};

/// How often a wait reads the process-wide cancellation flag, which wakes
/// nothing: the wait itself is woken by the child's parent. Task 8 of the
/// host's stage (the process's signal owner) removes this tick with the
/// flag.
const CANCELLATION_TICK: Duration = Duration::from_millis(20);

/// Whether the child runs, has exited by itself, or how it was ended.
#[derive(Clone, Copy)]
enum Life {
    Running,
    /// The leader exited by itself with this status; its group is not yet
    /// ended.
    Exited(ExitStatus),
    Ended(Ending),
}

/// The child's parent, with what the owner holds of it.
enum Parentage {
    /// A stub, reached through its channel.
    Stub(Link),
    /// The owner itself (only under the test owner).
    #[cfg(any(test, feature = "test-support"))]
    Owner(Group),
}

pub struct Child {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    interruptible: bool,
    deadline: Deadline,
    parent: Parentage,
    life: Life,
    grace: Grace,
}

impl Child {
    /// Spawn a program with nothing of its own to end
    /// ([`grace::NOTHING_TO_RELEASE`]).
    pub fn spawn(parent: Parent, program: &mut Program) -> Result<Self> {
        Self::spawn_with_grace(parent, program, grace::NOTHING_TO_RELEASE)
    }

    /// Spawn a program that is given `grace` between SIGTERM and SIGKILL
    /// by every end of this child, its owner's death included. The
    /// acceptance point is the parent's answer that the program started:
    /// before it, a refusal with the operating system's error of the failed
    /// step (a program that is not found is [`std::io::ErrorKind::NotFound`])
    /// and no child left running. A stub that another process kills before
    /// it answers is the one exception: the refusal is
    /// [`std::io::ErrorKind::BrokenPipe`], and the program may have started,
    /// its group with no owner. A process that ignores SIGCHLD starts
    /// nothing: [`SigchldIgnored`].
    pub fn spawn_with_grace(parent: Parent, program: &mut Program, grace: Grace) -> Result<Self> {
        super::check_cancelled()?;
        Self::spawn_ignoring(
            parent,
            program,
            grace,
            crate::proc::IgnoredSignals::of_this_process()?,
        )
    }

    /// [`Self::spawn_with_grace`] in a process that ignores `ignored`.
    fn spawn_ignoring(
        parent: Parent,
        program: &mut Program,
        grace: Grace,
        ignored: crate::proc::IgnoredSignals,
    ) -> Result<Self> {
        // SOURCE: signal(7): a child created by fork inherits its parent's
        // dispositions, and execve leaves an ignored signal ignored; so the
        // stub, and the test owner's leader's parent (this process), ignore
        // SIGCHLD where this process does. wait(2), NOTES: with SIGCHLD
        // ignored, a child that ends is not left a zombie, and a wait for it
        // fails with ECHILD: its parent could neither read its exit nor keep
        // its group's identifier while it ends the group. sigaction(2):
        // `SA_NOCLDWAIT` on a SIGCHLD handler reaps the same way; it is not
        // read here. execve(2) resets a handled signal to its default, so a
        // stub never has it; the test owner's process may.
        if ignored.holds(rustix::process::Signal::CHILD) {
            return Err(SigchldIgnored.into());
        }
        let (parent, stdin, stdout, stderr) = match parent.kind() {
            Kind::Stub => {
                let started = crate::stub::start(program, grace.duration())?;
                (
                    Parentage::Stub(started.link),
                    started.stdin,
                    started.stdout,
                    started.stderr,
                )
            }
            #[cfg(any(test, feature = "test-support"))]
            Kind::Owner => {
                let mut group = Group::start(&mut program.std_command()?)?;
                let leader = group.leader();
                let pipes = (
                    leader.stdin.take(),
                    leader.stdout.take(),
                    leader.stderr.take(),
                );
                (Parentage::Owner(group), pipes.0, pipes.1, pipes.2)
            }
        };
        Ok(Self {
            stdin,
            stdout,
            stderr,
            interruptible: !super::cancellation::in_cleanup(),
            deadline: super::cancellation::cleanup_deadline()
                .map_or_else(Deadline::never, Deadline::from),
            parent,
            life: Life::Running,
            grace,
        })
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
    /// deadline that passed before the deadline's end found the leader
    /// exited is [`DeadlineExceeded`], a cancellation before the
    /// cancellation's end found it [`crate::Cancelled`]; the group is ended in
    /// both. A leader that had exited by itself answers its status, however
    /// late its owner looked.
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
    /// with the stop and answers how that went; where that end finds the
    /// leader already exited by itself (it exited before its owner looked,
    /// or while the end was asked), the answer is its exit,
    /// [`Outcome::Exited`]. The wait is woken by the child's parent.
    pub fn wait_or_end(&mut self, deadline: Deadline) -> std::result::Result<Outcome, EndFailed> {
        let deadline = deadline.sooner(self.deadline);
        loop {
            match self.life {
                Life::Ended(ending) => return Ok(Outcome::EndedBefore(ending)),
                Life::Exited(status) => {
                    self.end()?;
                    return Ok(Outcome::Exited(status));
                }
                Life::Running => {}
            }
            if self.interruptible && super::cancellation_requested() {
                return self
                    .stop()
                    .map(|ending| exit_first(ending, Outcome::Cancelled));
            }
            let tick = match deadline.remaining(Instant::now()) {
                Remaining::Spent => {
                    return self
                        .stop()
                        .map(|ending| exit_first(ending, Outcome::DeadlinePassed));
                }
                Remaining::For(left) => left.min(CANCELLATION_TICK),
                Remaining::NoLimit => CANCELLATION_TICK,
            };
            self.observe(Some(tick)).map_err(EndFailed::group)?;
        }
    }

    /// Whether the leader has exited, without reaping it: after it answered
    /// `Some`, the owner still calls [`Self::stop`], which ends what is left
    /// of the group and returns the status.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if let Life::Running = self.life {
            self.observe(Some(Duration::ZERO))?;
        }
        Ok(match self.life {
            Life::Running => None,
            Life::Exited(status) => Some(status),
            Life::Ended(ending) => Some(ending.status()),
        })
    }

    /// The answering stop: end the group now, SIGTERM, the grace named at
    /// the spawn, then SIGKILL, and reap the leader last. A second stop
    /// answers what the first did.
    pub fn stop(&mut self) -> std::result::Result<Ending, EndFailed> {
        if let Life::Ended(ending) = self.life {
            return Ok(ending);
        }
        self.end()
    }

    /// Close stdin, drain both output streams and wait until `deadline`.
    pub fn wait_with_output_until(self, deadline: Deadline) -> Result<Output> {
        super::collect_output(self, || deadline)
    }

    /// Close stdin, drain both output streams and wait for the child's exit
    /// until `deadline`, as [`Self::wait_or_end`]: the wait's answer, and
    /// what was read of both streams whatever it was. An error only where
    /// a reader could not start.
    pub fn wait_with_output_or_end(self, deadline: Deadline) -> Result<super::Captured> {
        super::capture_until(self, || deadline)
    }

    /// Learn whether the leader has exited, waiting up to `timeout` to be
    /// woken by its parent.
    fn observe(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        let exited = match &self.parent {
            Parentage::Stub(link) => match link.receive(timeout)? {
                Some(Answer::Exited(status)) => Some(status),
                Some(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "the process stub answered no question",
                    ));
                }
                None => None,
            },
            #[cfg(any(test, feature = "test-support"))]
            Parentage::Owner(group) => match crate::stub::readable(group.pidfd(), timeout)? {
                true => group.leader_exit()?,
                false => None,
            },
        };
        if let Some(status) = exited {
            self.life = Life::Exited(status);
        }
        Ok(())
    }

    /// The parent's end of the group: SIGTERM, the grace, SIGKILL, reap.
    /// Every exit of the leader by itself read on the way is kept, so the
    /// status stays with a failure of this end and with every end after
    /// it; an answered end is the outcome whatever follows it.
    fn end(&mut self) -> std::result::Result<Ending, EndFailed> {
        let ended = match &mut self.parent {
            Parentage::Stub(link) => {
                let life = &mut self.life;
                // An exit the stub sent before the end is asked, before it
                // ended where it did, stays the leader's status.
                take_sent_exits(link, life)
                    .map_err(|error| EndFailed::group(error).after_exit(exit_of(*life)))?;
                if let Err(error) = link.end() {
                    // The stub may have sent the exit, then ended, between
                    // that look and the request: its channel's end, read
                    // after what it sent, names why the request failed.
                    let error = take_sent_exits(link, life).err().unwrap_or(error);
                    return Err(EndFailed::group(error).after_exit(exit_of(*life)));
                }
                let answer = loop {
                    match link.receive(None) {
                        // The leader's exit crossed the request.
                        Ok(Some(Answer::Exited(status))) => *life = Life::Exited(status),
                        Ok(None) => {}
                        Ok(Some(answer)) => break answer,
                        Err(error) => {
                            return Err(EndFailed::group(error).after_exit(exit_of(*life)));
                        }
                    }
                };
                match answer {
                    Answer::Ended(ended) => ended,
                    Answer::EndFailed(errno, left, told) => {
                        // The stub exits once it answered an end.
                        link.reap();
                        return Err(EndFailed::told(errno, left, told).after_exit(exit_of(*life)));
                    }
                    Answer::Started(_) | Answer::Refused(_) | Answer::Exited(_) => {
                        return Err(EndFailed::group(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "the process stub answered an end with no end",
                        ))
                        .after_exit(exit_of(*life)));
                    }
                }
            }
            #[cfg(any(test, feature = "test-support"))]
            Parentage::Owner(group) => group.end(exit_of(self.life), self.grace.duration())?,
        };
        let ending = match ended {
            Ended::ExitedBefore(status) => Ending::ExitedBefore(status),
            Ended::WithinGrace(status) => Ending::WithinGrace(status),
            Ended::Killed(status) => Ending::Killed {
                status,
                grace: self.grace,
            },
            Ended::Unseen {
                status,
                exited_before,
                unlisted,
            } => Ending::Unseen {
                status,
                exited_before,
                grace: self.grace,
                unlisted,
            },
        };
        self.life = Life::Ended(ending);
        match &mut self.parent {
            // The stub exits once it answered an end.
            Parentage::Stub(link) => link.reap(),
            #[cfg(any(test, feature = "test-support"))]
            Parentage::Owner(_) => {}
        }
        Ok(ending)
    }
}

impl Drop for Child {
    /// The last resort.
    fn drop(&mut self) {
        if let Life::Ended(_) = self.life {
            return;
        }
        match &mut self.parent {
            Parentage::Stub(link) => link.kill(),
            #[cfg(any(test, feature = "test-support"))]
            Parentage::Owner(group) => {
                let _ = group.kill();
            }
        }
    }
}

/// The leader's own exit, where it was read.
fn exit_of(life: Life) -> Option<ExitStatus> {
    match life {
        Life::Exited(status) => Some(status),
        Life::Running | Life::Ended(_) => None,
    }
}

/// Take what `link` holds without waiting: an exit of the leader the stub
/// sent becomes `life`. Nothing else is sent before an end is asked; the
/// channel's end, once what was sent is read, is the stub's death.
fn take_sent_exits(link: &Link, life: &mut Life) -> std::io::Result<()> {
    loop {
        match link.receive(Some(Duration::ZERO))? {
            Some(Answer::Exited(status)) => *life = Life::Exited(status),
            None => return Ok(()),
            Some(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the process stub answered no question",
                ));
            }
        }
    }
}

/// What a wait that ended the group answers: the leader's own exit where
/// the end found it exited (an exit that happened is the outcome, however
/// late its owner looked), otherwise `ended` with how the group was ended.
fn exit_first(ending: Ending, ended: fn(Ending) -> Outcome) -> Outcome {
    match ending {
        Ending::ExitedBefore(status)
        | Ending::Unseen {
            status,
            exited_before: true,
            ..
        } => Outcome::Exited(status),
        Ending::WithinGrace(_)
        | Ending::Killed { .. }
        | Ending::Unseen {
            exited_before: false,
            ..
        } => ended(ending),
    }
}

/// A spawn refused because this process ignores SIGCHLD, a disposition the
/// process that started it set and `exec` keeps: the kernel would reap the
/// child's leader at its exit, and its parent could neither read the exit
/// nor keep the group's identifier while it ends the group.
#[derive(Debug)]
pub struct SigchldIgnored;
impl std::fmt::Display for SigchldIgnored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "SIGCHLD is ignored in this process (set by what started it, kept by exec): \
             no child is started, since its exit would be reaped unreported",
        )
    }
}
impl std::error::Error for SigchldIgnored {}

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
