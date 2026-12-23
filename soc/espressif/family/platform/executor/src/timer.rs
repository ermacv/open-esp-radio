//! The time a program lends: [`Timer`], by which a task waits, and [`SystemClock`],
//! which anyone reads.
//!
//! Both are made of a started timer alone ([`Time`](crate::Time)) and read the
//! image's axis, which starts
//! [`CLOCK_EPOCH_OFFSET`](oer_portable_time_contracts_clock::CLOCK_EPOCH_OFFSET) past
//! its counter's zero.
//!
//! A wait registers with the task whose waker polls it: the executor knows its task by
//! the waker, so a program never names one. **A wait polled with a waker of another
//! kind** (a join that wakes its children one by one, a combinator's own) **is woken at
//! once**, and so is polled again and again until its deadline: it ends when it is
//! due, and the executor's other tasks run between its polls.

use core::{
    future::Future,
    marker::PhantomData,
    pin::Pin,
    task::{Context, Poll, Waker},
};

use oer_portable_time_contracts_clock::{Clock, Timer as WaitsFor, counted_at, image_instant};
use oer_portable_time_values::{Duration, Instant};

use crate::task::{TaskId, Wakes};

/// A binding's counter and timer queues, as a wait reaches them.
pub trait Waits: Wakes {
    /// What the counter has counted.
    fn counted() -> Duration;
    /// Wake `task` at `at`, or at its earlier deadline.
    fn register(at: Duration, task: TaskId) -> Registration;
}

/// What became of a wake's registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Registration {
    /// It lies in the queue of the task's executor.
    Queued,
    /// The caller is not in the context of the task's executor: nothing is registered,
    /// and the task asks again from its own.
    Elsewhere,
}

/// Wake `waker` at `at`: through its executor's queue where it is a task's of binding
/// `B` that polls now, else at once, so that it asks again.
pub(crate) fn schedule<B: Wakes>(waker: &Waker, register: impl FnOnce(TaskId) -> Registration) {
    match TaskId::of::<B>(waker).map(register) {
        Some(Registration::Queued) => {}
        Some(Registration::Elsewhere) | None => waker.wake_by_ref(),
    }
}

/// The image's clock: a copy goes anywhere, to a level's task and to who only reads.
/// It is made of a started timer, so its counter runs.
pub struct SystemClock<B>(PhantomData<fn() -> B>);

impl<B> SystemClock<B> {
    /// The clock of a timer that is started.
    pub(crate) const fn started() -> Self {
        Self(PhantomData)
    }
}

impl<B> Clone for SystemClock<B> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<B> Copy for SystemClock<B> {}

impl<B: Waits> Clock for SystemClock<B> {
    fn now(&self) -> Instant {
        image_instant(B::counted())
    }
}

/// The timer lent to the tasks of an executor, for as long as the time it is lent by
/// (`Time::timer`). It stays in that executor's context: it is not `Send`.
pub struct Timer<'t, B> {
    clock: SystemClock<B>,
    /// Lent by the hart-local authority over the timers.
    _time: PhantomData<(&'t (), *const ())>,
}

impl<B> Timer<'_, B> {
    /// A timer of the time whose clock this is, for as long as its borrow.
    pub(crate) const fn of(clock: SystemClock<B>) -> Self {
        Self {
            clock,
            _time: PhantomData,
        }
    }
}

impl<B> Clone for Timer<'_, B> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<B> Copy for Timer<'_, B> {}

impl<B: Waits> Clock for Timer<'_, B> {
    fn now(&self) -> Instant {
        self.clock.now()
    }
}

impl<B: Waits> WaitsFor for Timer<'_, B> {
    fn wait_until(&self, deadline: Instant) -> impl Future<Output = ()> {
        Until::<B> {
            deadline,
            _binding: PhantomData,
        }
    }
}

/// A wait for `deadline`. Dropped, it leaves at most one early wake behind.
struct Until<B> {
    deadline: Instant,
    _binding: PhantomData<fn() -> B>,
}

impl<B: Waits> Future for Until<B> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // Before the counter's zero is before now.
        let Some(at) = counted_at(self.deadline) else {
            return Poll::Ready(());
        };
        if at <= B::counted() {
            return Poll::Ready(());
        }
        schedule::<B>(cx.waker(), |task| B::register(at, task));
        Poll::Pending
    }
}

#[cfg(test)]
mod tests;
