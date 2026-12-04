//! The time a link's waits are bounded by: the host's monotonic time in
//! production ([`HostClock`]), a virtual clock in tests (the
//! `test-support` feature's `VirtualTime`).
//!
//! A caller's wait for a frame blocks on the link's own notification; the
//! clock says how long it may block before it looks at the time again, and
//! wakes it when its deadline comes on a clock whose time the host does not
//! move.

use std::task::Waker;

use oer_portable_time::Instant;

/// The time a link's waits are bounded by.
pub trait LinkClock: oer_portable_clock::Clock + Send + Sync {
    /// A wait until `deadline` is about to block: `waker` is woken when
    /// `deadline` comes. The answer is how long the wait may block before
    /// it looks at the clock again.
    fn wake_at(&self, deadline: Instant, waker: &Waker) -> std::time::Duration;

    /// The wait that `waker` wakes ended: it is woken no more.
    fn ended(&self, waker: &Waker);
}

/// The host's monotonic time, from the moment the clock was made, offset as
/// every clock of the time contract is
/// ([`oer_portable_clock::CLOCK_EPOCH_OFFSET`]).
#[derive(Clone, Copy, Debug)]
pub struct HostClock {
    made: std::time::Instant,
}

impl HostClock {
    pub fn new() -> Self {
        Self {
            made: std::time::Instant::now(),
        }
    }
}

impl Default for HostClock {
    fn default() -> Self {
        Self::new()
    }
}

impl oer_portable_clock::Clock for HostClock {
    fn now(&self) -> Instant {
        let elapsed = u64::try_from(self.made.elapsed().as_micros()).unwrap_or(u64::MAX);
        Instant::EPOCH
            .saturating_add(oer_portable_clock::CLOCK_EPOCH_OFFSET)
            .saturating_add(oer_portable_time::Duration::from_micros(elapsed))
    }
}

impl LinkClock for HostClock {
    /// The host's time passes by itself: the wait blocks until its deadline
    /// and needs no waking.
    fn wake_at(&self, deadline: Instant, _: &Waker) -> std::time::Duration {
        let now = oer_portable_clock::Clock::now(self);
        std::time::Duration::from_micros(deadline.saturating_duration_since(now).as_micros())
    }

    fn ended(&self, _: &Waker) {}
}

/// `timeout` as a span of the time contract, saturated at its end: such a
/// deadline never comes.
pub(crate) fn span(timeout: std::time::Duration) -> oer_portable_time::Duration {
    oer_portable_time::Duration::from_micros(u64::try_from(timeout.as_micros()).unwrap_or(u64::MAX))
}
