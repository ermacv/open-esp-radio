//! The time a program lends: [`Timer`], by which a task waits, and [`SystemClock`],
//! which anyone reads.
//!
//! Both read the image's axis, which starts
//! [`CLOCK_EPOCH_OFFSET`](oer_portable_time_contracts_clock::CLOCK_EPOCH_OFFSET) past
//! its counter's zero.
//!
//! A wait stands with the task whose waker polls it: the executor knows its task by
//! the waker, so a program never names one. **A wait polled with a waker of another
//! kind** (a join that wakes its children one by one, a combinator's own, another
//! executor's task) **is woken at once**, and so is polled again and again until its
//! deadline: it ends when it is due, and the executor's other tasks run between its polls.

use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use oer_ip_espressif_systimer_access_order::{Count, CounterLatch, count};
use oer_portable_time_contracts_clock::{Clock, Timer as WaitsFor, counted_at, image_instant};
use oer_portable_time_values::Instant;
#[cfg(feature = "chip")]
use oer_portable_values_bounded::Length;

#[cfg(feature = "chip")]
use crate::task::MAX_TASKS;
use crate::{
    SoftwareInterrupt, Waits,
    task::{TaskId, Wakes},
};

/// A binding's counter, as a clock reads it.
pub trait Counts: Wakes {
    type Counter: CounterLatch + Sync + 'static;
}

/// The image's clock: a copy goes anywhere, to a level's task and to who only reads.
/// It is made of a started timer's counter, so that runs.
pub struct SystemClock<B: Counts>(&'static B::Counter);

impl<B: Counts> Clone for SystemClock<B> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<B: Counts> Copy for SystemClock<B> {}

impl<B: Counts> SystemClock<B> {
    /// The clock of a counter that was checked to count.
    pub(crate) const fn of(counter: &'static B::Counter) -> Self {
        Self(counter)
    }

    /// The counter's latch, for who loads an alarm by it, or reads it in a way of its own.
    pub const fn latch(self) -> &'static B::Counter {
        self.0
    }

    /// When the counter stands at `at`, by this clock.
    pub fn instant(&self, at: Count) -> Instant {
        image_instant(<B::Counter as CounterLatch>::RATE.counted(at))
    }

    /// Where the counter itself stands, for who measures by its steps.
    pub fn count(&self) -> Count {
        count(self.0)
    }
}

impl<B: Counts> Clock for SystemClock<B> {
    fn now(&self) -> Instant {
        self.instant(self.count())
    }
}

/// The timer lent to the tasks of executor `SWI`, for as long as the place of its deadlines.
/// It stays on that executor's hart: it is not `Send`.
pub struct Timer<'t, B: Counts, const SWI: u8> {
    clock: SystemClock<B>,
    waits: &'t Waits,
}

impl<'t, B: Counts, const SWI: u8> Timer<'t, B, SWI> {
    /// The timer of the executor that serves `waits`.
    pub(crate) const fn of(clock: SystemClock<B>, waits: &'t Waits) -> Self {
        Self { clock, waits }
    }

    /// Whether a task of this executor was woken since its round began, by a handler or from the other hart: a task that is about to hold its
    /// hart off for long asks, with the interrupts masked.
    #[cfg(feature = "chip")]
    pub fn woken(&self) -> bool {
        crate::executor::woken(
            const { SoftwareInterrupt::constant::<SWI>() },
            const { Length::constant::<MAX_TASKS>() },
        )
    }
}

impl<B: Counts, const SWI: u8> Clone for Timer<'_, B, SWI> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<B: Counts, const SWI: u8> Copy for Timer<'_, B, SWI> {}

impl<B: Counts, const SWI: u8> Clock for Timer<'_, B, SWI> {
    fn now(&self) -> Instant {
        self.clock.now()
    }
}

impl<B: Counts, const SWI: u8> WaitsFor for Timer<'_, B, SWI> {
    fn wait_until(&self, deadline: Instant) -> impl Future<Output = ()> {
        Until {
            deadline,
            timer: *self,
        }
    }
}

/// A wait for `deadline`. Dropped, it leaves at most one early wake behind.
struct Until<'t, B: Counts, const SWI: u8> {
    deadline: Instant,
    timer: Timer<'t, B, SWI>,
}

impl<B: Counts, const SWI: u8> Future for Until<'_, B, SWI> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // Before the counter's zero is before now.
        let Some(at) = counted_at(self.deadline) else {
            return Poll::Ready(());
        };
        let at = <B::Counter as CounterLatch>::RATE.at(at);
        if at.count() <= self.timer.clock.count().count() {
            return Poll::Ready(());
        }
        match TaskId::of::<B>(cx.waker()) {
            Some(task) if task.executor() == const { SoftwareInterrupt::constant::<SWI>() } => {
                self.timer.waits.wake_at(task.index(), at)
            }
            Some(_) | None => cx.waker().wake_by_ref(),
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests;
