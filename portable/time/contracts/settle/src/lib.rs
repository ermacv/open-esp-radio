#![no_std]
#![forbid(unsafe_code)]
#![expect(clippy::cast_possible_truncation, reason = "the rows no step rewrites")]

//! The one named settle: a busy-wait of known length, at most
//! [`SettleLimit::MAX`], counted in the cycles of the caller's counter.
//!
//! A settle repeats an attempt until it yields a value or the limit has
//! passed; the first attempt always runs, and so does one attempt after the
//! limit was seen, so an interrupt between an attempt and the counter check
//! never ends a settle whose hardware completed meanwhile. It is the only busy-wait a driver
//! may make, and it counts against the step bound of its context. A wait of
//! unknown length is a timer-woken step with a deadline instead.

use oer_portable_time_values::Duration;
use oer_portable_values_counter::{Reading, Ticks};

/// The longest a settle may wait: nonzero and at most [`Self::MAX`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SettleLimit(Duration);

impl SettleLimit {
    /// The longest busy-wait a driver may make.
    pub const MAX: Duration = Duration::from_micros(20);

    /// Reject a zero limit, and one beyond [`Self::MAX`].
    pub const fn new(limit: Duration) -> Option<Self> {
        if limit.as_micros() == 0 || limit.as_micros() > Self::MAX.as_micros() {
            None
        } else {
            Some(Self(limit))
        }
    }

    /// The limit of `MICROS` microseconds, checked where it is
    /// monomorphized: a zero or one beyond [`Self::MAX`] refuses to build.
    ///
    /// ```compile_fail,E0080
    /// let limit = oer_portable_time_contracts_settle::SettleLimit::constant::<21>();
    /// # let _ = limit;
    /// ```
    pub const fn constant<const MICROS: u64>() -> Self {
        const {
            match Self::new(Duration::from_micros(MICROS)) {
                Some(limit) => limit,
                None => panic!("a settle lies within the longest a settle may wait"),
            }
        }
    }

    /// The limit.
    pub const fn limit(self) -> Duration {
        self.0
    }

    /// The limit in whole microseconds: at most 20.
    pub const fn micros(self) -> u32 {
        // A limit is at most `MAX`, 20 µs: it fits a `u32`.
        const {
            if Self::MAX.as_micros() > u32::MAX as u64 {
                panic!("a settle's longest limit fits a u32 of microseconds");
            }
        };
        self.0.as_micros() as u32
    }
}

/// What a wait asks of its counter as it begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ask {
    /// A length to pass whatever the hardware does ([`hold`]).
    Hold(SettleLimit),
    /// At most a length: the wait ends sooner with its attempt's value
    /// ([`settle`]).
    Poll(SettleLimit),
}

impl Ask {
    /// The length asked for.
    pub const fn limit(self) -> SettleLimit {
        match self {
            Self::Hold(limit) | Self::Poll(limit) => limit,
        }
    }
}

/// The counter a settle is counted on: the ticks of a limit, and one
/// reading. Its readings run at the rate the limit's ticks are counted in,
/// and a settle starts and ends on one counter, which its type names.
pub trait SettleCounter {
    /// The counter that is read.
    type Counter;
    /// A wait begins and asks `ask`: the ticks of its limit, as
    /// [`cycles`](Self::cycles) counts them. Its readings follow.
    ///
    /// [`settle`] and [`hold`] alone call it, once a wait. A counter that is
    /// told what begins may do more than count: a timer may sleep through a
    /// hold, which reads nothing until its end, where a poll has to look
    /// again. One that only counts, as a chip's does, leaves it as it is; one
    /// that lends another's count passes it on.
    #[inline]
    fn begin(&self, ask: Ask) -> Ticks<Self::Counter> {
        self.cycles(ask.limit())
    }
    /// The ticks of `limit`, rounded up: a settle is at least its limit. A
    /// conversion: no wait begins by it.
    fn cycles(&self, limit: SettleLimit) -> Ticks<Self::Counter>;
    /// Where the counter stands.
    fn sample(&self) -> Reading<Self::Counter>;
}

/// A lent counter counts as its owner's.
impl<K: SettleCounter + ?Sized> SettleCounter for &K {
    type Counter = K::Counter;
    #[inline]
    fn begin(&self, ask: Ask) -> Ticks<K::Counter> {
        (**self).begin(ask)
    }
    fn cycles(&self, limit: SettleLimit) -> Ticks<K::Counter> {
        (**self).cycles(limit)
    }
    fn sample(&self) -> Reading<K::Counter> {
        (**self).sample()
    }
}

/// One settle: its limit and the counter that counts it.
pub struct Settle<'counter, K: SettleCounter + ?Sized> {
    limit: SettleLimit,
    counter: &'counter K,
}

impl<K: SettleCounter + ?Sized> Clone for Settle<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: SettleCounter + ?Sized> Copy for Settle<'_, K> {}

impl<'counter, K: SettleCounter + ?Sized> Settle<'counter, K> {
    /// Settle within `limit` as `counter` counts it.
    pub const fn new(limit: SettleLimit, counter: &'counter K) -> Self {
        Self { limit, counter }
    }

    /// The settle's limit.
    pub const fn limit(&self) -> SettleLimit {
        self.limit
    }
}

impl<K: SettleCounter + ?Sized> core::fmt::Debug for Settle<'_, K> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Settle")
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// The attempt yielded no value within the settle's limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unsettled;

/// Repeat `attempt` until it yields a value or the settle's limit has
/// passed; the first attempt always runs, and the last one runs after the
/// limit was seen. The limit is counted from the settle's own start, its
/// first sample: what ran before it is not counted against it.
pub fn settle<K: SettleCounter + ?Sized, T>(
    settle: Settle<'_, K>,
    attempt: impl FnMut() -> Option<T>,
) -> Result<T, Unsettled> {
    until(settle.counter, Ask::Poll(settle.limit), attempt)
}

/// The one loop of a wait that asks `ask` of `counter`.
fn until<K: SettleCounter + ?Sized, T>(
    counter: &K,
    ask: Ask,
    mut attempt: impl FnMut() -> Option<T>,
) -> Result<T, Unsettled> {
    let limit = counter.begin(ask);
    let start = counter.sample();
    loop {
        // Sample before the attempt: the attempt that follows a passed
        // limit is the last one. A settle's few thousand ticks are far below
        // the counter's width.
        let passed = counter.sample().since(start) >= limit;
        if let Some(value) = attempt() {
            return Ok(value);
        }
        if passed {
            return Err(Unsettled);
        }
    }
}

/// Wait out a settle's whole limit: the hold of a named length, an attempt
/// that never yields. It returns once the limit has passed on the settle's
/// counter.
pub fn hold<K: SettleCounter + ?Sized>(length: Settle<'_, K>) {
    let Err(Unsettled) = until(length.counter, Ask::Hold(length.limit), || {
        None::<core::convert::Infallible>
    });
}

/// A wait of the hardware, used once: its limit is counted from its own
/// start, its first sample, so what ran before it (an earlier command, a
/// preemption of any length) is not counted against it. A device whose
/// transaction waits for its hardware takes one by value and uses a copy
/// for each of its waits; what the wait is (a named settle, a boot's
/// bounded wait) is its caller's.
pub trait Wait: Copy {
    /// How the wait ran out.
    type Exhausted;
    /// Sample until `idle`: the first sample is the wait's first attempt,
    /// and a sample taken once the limit was seen is its last.
    ///
    /// # Errors
    ///
    /// A sample taken at least the limit after the wait's start found the
    /// hardware busy.
    fn until_idle(self, idle: impl FnMut() -> bool) -> Result<(), Self::Exhausted>;
}

/// A named settle as a device's wait.
impl<K: SettleCounter + ?Sized> Wait for Settle<'_, K> {
    type Exhausted = Unsettled;
    fn until_idle(self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        settle(self, || idle().then_some(()))
    }
}

#[cfg(test)]
mod tests;
