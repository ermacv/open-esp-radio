//! Each test owns its virtual clock; a peer is always ready.
use core::ops::Deref;
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Instant;

pub(crate) struct VirtualClock<const N: usize = 8> {
    clock: oer_portable_time_model::VirtualClock<N>,
}
impl<const N: usize> VirtualClock<N> {
    pub(crate) fn new() -> Self {
        Self::starting_at(Instant::EPOCH)
    }
    pub(crate) fn starting_at(at: Instant) -> Self {
        Self {
            clock: oer_portable_time_model::VirtualClock::starting_at(at),
        }
    }
}
impl<const N: usize> Deref for VirtualClock<N> {
    type Target = oer_portable_time_model::VirtualClock<N>;
    fn deref(&self) -> &Self::Target {
        &self.clock
    }
}
impl<const N: usize> Clock for VirtualClock<N> {
    fn now(&self) -> Instant {
        self.clock.now()
    }
}
impl<const N: usize> Timer for VirtualClock<N> {
    fn wait_until(&self, at: Instant) -> impl core::future::Future<Output = ()> {
        self.clock.wait_until(at)
    }
}
/// The settle counter beside the timer: one cycle a microsecond of the
/// clock's time, wrapping. Each sample steps the clock one microsecond, as
/// a running counter moves between two reads, so a spun settle ends.
impl<const N: usize> oer_portable_time_contracts_settle::SettleCounter for VirtualClock<N> {
    fn cycles(&self, limit: oer_portable_time_contracts_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        let now = self.clock.now();
        self.clock
            .advance(oer_portable_time_values::Duration::from_micros(1))
            .expect("a test's clock steps within its range");
        sample_at(now)
    }
}

/// A settle counter's sample at `now`: its microsecond, wrapping.
pub(crate) fn sample_at(now: Instant) -> u32 {
    oer_portable_values_bounded::bits::U32::<32>::field_u64::<0>(now.as_micros()).get()
}
/// A bare counter counts no wait: the tests that read a tally give their own.
impl crate::wait::WaitTally for oer_portable_time_model::VirtualCounter {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(
        &self,
        _kind: crate::wait::Polled,
        _reads: u32,
        _ready: crate::wait::Seen,
        _taken: u64,
    ) {
    }
}
/// A test counts no wait unless it says so.
impl<const N: usize> crate::wait::WaitTally for VirtualClock<N> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(
        &self,
        _kind: crate::wait::Polled,
        _reads: u32,
        _ready: crate::wait::Seen,
        _taken: u64,
    ) {
    }
}

impl<const N: usize> Default for VirtualClock<N> {
    fn default() -> Self {
        Self::new()
    }
}
