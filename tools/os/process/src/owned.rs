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
    /// and no child left running.
    pub fn spawn_with_grace(parent: Parent, program: &mut Program, grace: Grace) -> Result<Self> {
        super::check_cancelled()?;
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
                let mut group = Group::start(&mut in_process::command(program)?)?;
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
    /// with the stop and answers how that went. The wait is woken by the
    /// child's parent.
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
                return self.stop().map(Outcome::Cancelled);
            }
            let tick = match deadline.remaining(Instant::now()) {
                Remaining::Spent => return self.stop().map(Outcome::DeadlinePassed),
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
    fn end(&mut self) -> std::result::Result<Ending, EndFailed> {
        let ended = match &mut self.parent {
            Parentage::Stub(link) => {
                link.end().map_err(EndFailed::group)?;
                let answer = loop {
                    match link.receive(None).map_err(EndFailed::group)? {
                        // The leader's exit crossed the request.
                        Some(Answer::Exited(_)) | None => {}
                        Some(answer) => break answer,
                    }
                };
                // The stub exits once it answered an end.
                link.reap().map_err(EndFailed::group)?;
                match answer {
                    Answer::Ended(ended) => ended,
                    Answer::EndFailed(errno, left) => return Err(EndFailed::told(errno, left)),
                    Answer::Started(_) | Answer::Refused(_) | Answer::Exited(_) => {
                        return Err(EndFailed::group(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "the process stub answered an end with no end",
                        )));
                    }
                }
            }
            #[cfg(any(test, feature = "test-support"))]
            Parentage::Owner(group) => {
                let exited = match self.life {
                    Life::Exited(status) => Some(status),
                    Life::Running | Life::Ended(_) => {
                        group.leader_exit().map_err(EndFailed::group)?
                    }
                };
                group.end(exited, self.grace.duration())?
            }
        };
        let ending = match ended {
            Ended::ExitedBefore(status) => Ending::ExitedBefore(status),
            Ended::WithinGrace(status) => Ending::WithinGrace(status),
            Ended::Killed(status) => Ending::Killed {
                status,
                grace: self.grace,
            },
        };
        self.life = Life::Ended(ending);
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

/// The test owner's start: the `std` command of a program in this process.
#[cfg(any(test, feature = "test-support"))]
mod in_process {
    use crate::program::{CoreDumps, Program, Stream};
    use std::process::Stdio;

    /// The `std` command that starts `program` in this process. A child of
    /// the test owner cannot be handed descriptors or a core limit: only a
    /// stub can set them up without code between `fork` and `exec`.
    pub(super) fn command(program: &Program) -> std::io::Result<std::process::Command> {
        if !program.handed_over.is_empty() || program.core_dumps == CoreDumps::None {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "a child of the test owner cannot be handed descriptors or a core limit",
            ));
        }
        let mut command = program.command(program.get_program(), program.get_args());
        command
            .stdin(stdio(&program.stdin)?)
            .stdout(stdio(&program.stdout)?)
            .stderr(stdio(&program.stderr)?);
        Ok(command)
    }

    fn stdio(stream: &Stream) -> std::io::Result<Stdio> {
        Ok(match stream {
            Stream::Inherit => Stdio::inherit(),
            Stream::Null => Stdio::null(),
            Stream::Piped => Stdio::piped(),
            Stream::Descriptor(descriptor) => Stdio::from(descriptor.try_clone()?),
        })
    }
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
