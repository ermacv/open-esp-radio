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
}

impl Ending {
    /// The leader's status.
    pub fn status(self) -> ExitStatus {
        match self {
            Self::ExitedBefore(status)
            | Self::WithinGrace(status)
            | Self::Killed { status, .. } => status,
        }
    }
}

/// What a wait for a child's own exit answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The leader exited by itself, with this status; what was left of its
    /// group was then ended.
    Exited(ExitStatus),
    /// The deadline passed and we ended the group.
    DeadlinePassed(Ending),
    /// The tool was cancelled and we ended the group.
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

/// An end that could not be done: the operating system's error and what
/// is known to be left.
#[derive(Debug)]
pub struct EndFailed {
    error: std::io::Error,
    left: Left,
}

impl EndFailed {
    pub(crate) fn group(error: impl Into<std::io::Error>) -> Self {
        Self {
            error: error.into(),
            left: Left::Group,
        }
    }

    pub(crate) fn process(error: impl Into<std::io::Error>) -> Self {
        Self {
            error: error.into(),
            left: Left::Process,
        }
    }

    /// What is known to be left.
    pub fn left(&self) -> Left {
        self.left
    }

    /// The operating system's error number, or `EIO` for an error it did
    /// not name: what a stub tells its owner.
    pub(crate) fn errno(&self) -> i32 {
        self.error
            .raw_os_error()
            .unwrap_or_else(|| rustix::io::Errno::IO.raw_os_error())
    }

    /// The failure a stub told of.
    pub(crate) fn told(errno: i32, left: Left) -> Self {
        Self {
            error: std::io::Error::from_raw_os_error(errno),
            left,
        }
    }
}

impl std::fmt::Display for EndFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let left = match self.left {
            Left::Group => "its leader is unreaped and its process group may still be alive",
            Left::Process => "the process is unreaped and may still be alive",
        };
        write!(f, "the child could not be ended ({}): {left}", self.error)
    }
}

impl std::error::Error for EndFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}
