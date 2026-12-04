//! How long a child has to end after SIGTERM before it is killed: one
//! ladder. A child's grace is a fact of the program it runs, so its spawn
//! names a rung and its ends take none. Each rung above the first is made
//! from the one beneath it with a margin, so a tool's grace is at least
//! that of the tool it runs, by how the constants are made.

use std::time::Duration;

/// A grace: a rung of the ladder below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grace(Duration);

impl Grace {
    /// How long the grace lasts.
    pub const fn duration(self) -> Duration {
        self.0
    }

    /// The rung above this one: this grace and `margin` more.
    const fn above(self, margin: Duration) -> Self {
        Self(self.0.saturating_add(margin))
    }
}

/// A program with nothing of its own to end: it dies on SIGTERM.
pub const NOTHING_TO_RELEASE: Grace = Grace(Duration::from_secs(1));

/// A program that releases something on SIGTERM before it ends (`udhcpc
/// -R` its lease).
pub const RELEASES_ON_SIGTERM: Grace = NOTHING_TO_RELEASE.above(Duration::from_secs(4));

/// A tool that ends a session on the stand: its operations, the board's
/// state and its lease (a scenario's host program).
pub const ENDS_A_STAND_SESSION: Grace = RELEASES_ON_SIGTERM.above(Duration::from_secs(55));

/// A tool that runs a tool which ends a session on the stand (the command
/// of a lease).
pub const RUNS_A_SESSION_ENDER: Grace = ENDS_A_STAND_SESSION.above(Duration::from_secs(5));

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A grace spent at once, for this crate's tests of a kill.
    pub(crate) const SPENT: Grace = Grace(Duration::ZERO);

    #[test]
    fn each_rung_holds_the_one_beneath_it_and_its_margin() {
        let rungs = [
            NOTHING_TO_RELEASE,
            RELEASES_ON_SIGTERM,
            ENDS_A_STAND_SESSION,
            RUNS_A_SESSION_ENDER,
        ]
        .map(|rung| rung.duration().as_secs());
        assert_eq!(rungs, [1, 5, 60, 65]);
    }
}
