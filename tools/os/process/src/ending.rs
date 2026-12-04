//! What an owner's explicit end of its child answers: how the child ended,
//! or what could not be done and what is known to be left.

use crate::grace::Grace;
use std::process::ExitStatus;

/// How a stop ended a child. Each case carries the leader's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The leader had already exited by itself when the stop began; what
    /// was left of its group was then ended.
    ExitedBefore(ExitStatus),
    /// SIGTERM, and the group was gone within the grace.
    WithinGrace(ExitStatus),
    /// The grace passed and the group was killed.
    Killed { status: ExitStatus, grace: Grace },
    /// The group's members could not be listed when the grace reached its
    /// bound (`unlisted`, the last listing's failure): the grace was kept
    /// on the leader alone, to its bound, and the group was then killed,
    /// unseen. `exited_before` says whether the leader had exited by itself
    /// before the stop began.
    Unseen {
        status: ExitStatus,
        exited_before: bool,
        grace: Grace,
        unlisted: Unlisted,
    },
}

impl Ending {
    /// The leader's status.
    pub fn status(self) -> ExitStatus {
        match self {
            Self::ExitedBefore(status)
            | Self::WithinGrace(status)
            | Self::Killed { status, .. }
            | Self::Unseen { status, .. } => status,
        }
    }
}

/// A listing of a group's members that failed: the operating system's
/// error, or `EIO` for an error it did not name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unlisted(i32);

impl Unlisted {
    /// The failure of a listing that failed with `error`.
    pub fn of(error: &std::io::Error) -> Self {
        Self(
            error
                .raw_os_error()
                .unwrap_or_else(|| rustix::io::Errno::IO.raw_os_error()),
        )
    }

    /// The failure a stub told of.
    pub(crate) fn told(errno: i32) -> Self {
        Self(errno)
    }

    /// The operating system's error number.
    pub(crate) fn errno(self) -> i32 {
        self.0
    }

    /// The listing's error.
    pub fn error(self) -> std::io::Error {
        std::io::Error::from_raw_os_error(self.0)
    }
}

/// What a wait for a child's own exit answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The leader exited by itself, with this status; what was left of its
    /// group was then ended.
    Exited(ExitStatus),
    /// The deadline passed before the leader exited, and we ended the
    /// group: within its grace ([`Ending::WithinGrace`]), killed after it
    /// ([`Ending::Killed`]), or killed after a grace whose last listing
    /// failed ([`Ending::Unseen`] with `exited_before: false`). The type
    /// admits [`Ending::ExitedBefore`] and an `Unseen` with
    /// `exited_before: true` here too; the wait answers both as
    /// [`Outcome::Exited`].
    DeadlinePassed(Ending),
    /// The tool was cancelled before the leader exited, and we ended the
    /// group, with the endings [`Outcome::DeadlinePassed`] names.
    Cancelled(Ending),
    /// An earlier end of this owner had ended the child; this is its
    /// answer.
    EndedBefore(Ending),
}

impl Outcome {
    /// The leader's status.
    pub fn status(self) -> ExitStatus {
        match self {
            Self::Exited(status) => status,
            Self::DeadlinePassed(ending) | Self::Cancelled(ending) | Self::EndedBefore(ending) => {
                ending.status()
            }
        }
    }

    /// How we ended the child, where we did.
    pub fn ending(self) -> Option<Ending> {
        match self {
            Self::Exited(_) => None,
            Self::DeadlinePassed(ending) | Self::Cancelled(ending) | Self::EndedBefore(ending) => {
                Some(ending)
            }
        }
    }
}

/// What is known to be left when an end failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// The leader is unreaped and its process group may still be alive.
    Group,
    /// The process (a foreground child, which has no group of ours) is
    /// unreaped and may still be alive.
    Process,
}

/// An end that could not be done: the operating system's error, what is
/// known to be left and, where it was read before the end failed, the
/// leader's status: its exit by itself is a confirmed result, and the
/// failure of the end beside it does not take it away.
#[derive(Debug)]
pub struct EndFailed {
    error: std::io::Error,
    left: Left,
    exited: Option<ExitStatus>,
}

impl EndFailed {
    pub(crate) fn group(error: impl Into<std::io::Error>) -> Self {
        Self {
            error: error.into(),
            left: Left::Group,
            exited: None,
        }
    }

    pub(crate) fn process(error: impl Into<std::io::Error>) -> Self {
        Self {
            error: error.into(),
            left: Left::Process,
            exited: None,
        }
    }

    /// This failure, of an end of a leader that had exited by itself with
    /// `status` where it is known.
    pub(crate) fn after_exit(mut self, status: Option<ExitStatus>) -> Self {
        if let Some(status) = status {
            self.exited = Some(status);
        }
        self
    }

    /// What is known to be left.
    pub fn left(&self) -> Left {
        self.left
    }

    /// The leader's status, where it had exited by itself and its exit was
    /// read before the end failed.
    pub fn exited(&self) -> Option<ExitStatus> {
        self.exited
    }

    /// The operating system's error number, or `EIO` for an error it did
    /// not name: what a stub tells its owner.
    pub(crate) fn errno(&self) -> i32 {
        self.error
            .raw_os_error()
            .unwrap_or_else(|| rustix::io::Errno::IO.raw_os_error())
    }

    /// The failure a stub told of.
    pub(crate) fn told(errno: i32, left: Left, exited: Option<ExitStatus>) -> Self {
        Self {
            error: std::io::Error::from_raw_os_error(errno),
            left,
            exited,
        }
    }
}

impl std::fmt::Display for EndFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let left = match self.left {
            Left::Group => "its leader is unreaped and its process group may still be alive",
            Left::Process => "the process is unreaped and may still be alive",
        };
        write!(f, "the child could not be ended ({}): {left}", self.error)?;
        match self.exited {
            Some(status) => write!(f, "; its leader had exited by itself with {status}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for EndFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}
