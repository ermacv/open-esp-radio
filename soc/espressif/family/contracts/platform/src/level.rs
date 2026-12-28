//! What a driver that owns a level task needs of it: its line, and what the
//! task's own future needs of its level. The executor implements them, once,
//! for its level task's line and raise; a driver names only these.

use core::future::Future;
use core::task::Context;

/// The line of a level task, as its owner uses it: a start with the proof
/// of its rest, a pend, its end waited for with the proof that it runs, and its retirement.
pub trait LevelTaskLine {
    /// The proof that the owner runs where the line's operations may.
    type Hart;
    /// The proof of the task's rest.
    type Resting;
    /// The proof that the task was started and that its end was not taken.
    type Running;
    /// The proof of the task's end.
    type Ended;
    /// What the task is started with.
    type Start;
    /// What its end gives back.
    type Output;

    /// Start the task with `start`, taking the proof of its rest: its line
    /// enabled and pended, the acceptance point. Refuses nothing. Who lets the proof that it
    /// gives go never takes the task's end.
    fn start(
        &mut self,
        resting: Self::Resting,
        start: Self::Start,
        hart: &Self::Hart,
    ) -> Self::Running;
    /// Pend the task's line from its owner.
    fn pend(&self, hart: &Self::Hart);
    /// The task's end: its output with the proof of it, once its future
    /// returned. It spends the proof that the task runs, so at rest, and a second time, nobody
    /// waits for an end.
    ///
    /// # Errors
    ///
    /// It runs still: the proof is given back, and `cx` is woken by the end.
    fn poll_ended(
        &mut self,
        running: Self::Running,
        cx: &mut Context<'_>,
    ) -> Result<(Self::Ended, Self::Output), Self::Running>;
    /// Retire the ended task, taking the proof of its end: its line
    /// disabled; the proof of its rest.
    fn retire(&mut self, ended: Self::Ended, hart: &Self::Hart) -> Self::Resting;
}

/// A level task's wait for its next entry: pending at its first poll,
/// ready at the next entry of the task's line. It wakes nothing and
/// registers nothing: the task gives the CPU up until a raiser of its line
/// pends it. Only the future of a level task awaits it.
pub trait LevelWait {
    /// The next entry of the awaiting level task.
    fn next_entry(&self) -> impl Future<Output = ()>;
}

/// What a running level task's future needs of its level: the raise of the
/// task below it, and the wait for its own next entry.
pub trait LevelRun: LevelWait {
    /// Pend the task below, from the raising level task.
    fn raise(&self);
}
