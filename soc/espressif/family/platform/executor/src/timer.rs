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
    num::NonZeroU64,
    pin::Pin,
    task::{Context, Poll},
};

use oer_portable_time_contracts_clock::{Clock, Timer as WaitsFor, counted_at, image_instant};
use oer_portable_time_values::{Duration, Instant};
use oer_soc_espressif_family_drivers_system_timer::{
    Count, CounterLatch, at_micros, count, micros,
};

use crate::{
    Waits,
    task::{TaskId, Wakes},
};

/// A binding's counter, as a clock reads it.
pub trait Counts: Wakes {
    type Counter: CounterLatch + Sync + 'static;
    /// Its steps in a microsecond.
    const RATE: NonZeroU64;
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

    /// Where the counter itself stands, for who measures by its steps.
    pub fn count(&self) -> Count {
        count(self.0)
    }
}

impl<B: Counts> Clock for SystemClock<B> {
    fn now(&self) -> Instant {
        image_instant(Duration::from_micros(micros(self.count(), B::RATE)))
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
        let at = at_micros(at.as_micros(), B::RATE);
        if at.count() <= self.timer.clock.count().count() {
            return Poll::Ready(());
        }
        match TaskId::of::<B>(cx.waker()) {
            Some(task) if task.executor() as u8 == SWI => {
                self.timer.waits.wake_at(task.index(), at)
            }
            Some(_) | None => cx.waker().wake_by_ref(),
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests;
