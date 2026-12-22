//! Cooperative admission between the atoms of a hardware future.

use oer_portable_clock::Timer;

/// What the executor answers a hardware future between two atoms.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a future that was not admitted yields before its next atom"]
pub enum Admission {
    /// Another atom may start. A task becoming ready after this answer can wait
    /// for at most that atom.
    Atom,
    /// The caller yields before it starts another atom.
    Yield,
}

/// A timer whose executor can admit another bounded hardware atom.
///
/// A hardware future checks it between complete, bounded atoms. The executor
/// accounts for ready tasks, interrupt facts awaiting delivery, and the current
/// task poll's execution guard; its caller does not inspect a run queue.
///
/// It answers [`Admission::Yield`] also before its continuous-poll guard expires,
/// reserving enough time for the atom and the caller's return path.
pub trait CooperativeTimer: Timer {
    /// Whether another atom may start now.
    fn admission(&self) -> Admission;
}
