//! How long a child has to end after SIGTERM before it is killed: one
//! ladder. A child's grace is a fact of the program it runs, so its spawn
//! names a rung and its ends take none. Each rung above the first is made
//! from the one beneath it with a margin ([`Grace::above`]), so a tool's grace
//! is at least that of the tool it runs, by how the constants are made. A rung
//! of one tool's own work lies with that tool.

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
    #[must_use]
    pub const fn above(self, margin: Duration) -> Self {
        Self(self.0.saturating_add(margin))
    }
}

/// A program with nothing of its own to end: it dies on SIGTERM.
pub const NOTHING_TO_RELEASE: Grace = Grace(Duration::from_secs(1));

/// A program that releases something on SIGTERM before it ends (`udhcpc
/// -R` its lease).
pub const RELEASES_ON_SIGTERM: Grace = NOTHING_TO_RELEASE.above(Duration::from_secs(4));

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A grace spent at once, for this crate's tests of a kill.
    pub(crate) const SPENT: Grace = Grace(Duration::ZERO);
    /// A grace no test spends.
    pub(crate) const LONG: Grace = RELEASES_ON_SIGTERM.above(Duration::from_secs(55));

    #[test]
    fn each_rung_holds_the_one_beneath_it_and_its_margin() {
        let rungs =
            [NOTHING_TO_RELEASE, RELEASES_ON_SIGTERM, LONG].map(|rung| rung.duration().as_secs());
        assert_eq!(rungs, [1, 5, 60]);
    }
}
