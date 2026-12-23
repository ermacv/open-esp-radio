//! When a device's status reads idle: a script of a host's busy time over
//! the run's time, for the models of devices that answer a command.

use oer_portable_machine_model::RunInstant;
use oer_portable_time_values::Duration;

/// When a device's status reads idle, by the run's time (made up for a
/// test: no device gives a figure here). A command is a write of the
/// device's command word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostIdle {
    /// From the first read.
    AtFirstRead,
    /// From this long after the run's start on.
    After(Duration),
    /// Idle until its first command; after each command, busy for this
    /// long, then idle until the next.
    AfterEachCommand(Duration),
    /// Idle until its first command, busy from it on.
    NeverAfterCommand,
    /// Never: every read finds the device busy.
    Never,
}

impl HostIdle {
    /// The scripts a comparison runs over a wait of `bound`: idle at once,
    /// after 5 µs, never; busy for each length from 0 to two microseconds
    /// past `bound` after every command, so that the bound passes at every
    /// point of a transaction (a poll's last read is a microsecond past its
    /// bound); and idle at the start and never after a command.
    pub fn every_for(bound: Duration) -> impl Iterator<Item = Self> {
        [
            Self::AtFirstRead,
            Self::After(Duration::from_micros(5)),
            Self::Never,
            Self::NeverAfterCommand,
        ]
        .into_iter()
        .chain(
            (0..=bound.as_micros().saturating_add(2))
                .map(|micros| Self::AfterEachCommand(Duration::from_micros(micros))),
        )
    }

    /// Whether a read at the run's time `now` finds the device idle, its
    /// last command made at `command`; none before the first.
    pub fn idle(self, now: RunInstant, command: Option<RunInstant>) -> bool {
        let at_least = |since: RunInstant, length: Duration| {
            now.checked_duration_since(since)
                .is_some_and(|passed| passed.as_micros() >= length.as_micros())
        };
        match self {
            Self::AtFirstRead => true,
            Self::After(length) => at_least(RunInstant::EPOCH, length),
            Self::AfterEachCommand(length) => command.is_none_or(|at| at_least(at, length)),
            Self::NeverAfterCommand => command.is_none(),
            Self::Never => false,
        }
    }
}
