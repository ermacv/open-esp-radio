//! Named boot waits under one boot deadline.
//!
//! The bootstrap runs before any executor: it polls the hardware. Each poll
//! is a [`BootWait`], a name and a bound the chip takes from its source, and
//! every wait runs under one [`BootDeadline`] whose [`BootBudget`] lies below
//! the RTC watchdog the bootloader armed. A wait ends with its value, or with
//! a [`WaitFailure`] naming it: past its own bound, or past the deadline.
//!
//! A poll's first attempt runs before it reads the time. Like
//! `oer-portable-time-contracts-settle`, it reads the time before each later one and
//! runs one attempt after the limit was seen, so an interrupt between an
//! attempt and the time check never fails a wait whose hardware completed
//! meanwhile.
//!
//! A wait's bound is the least time it gives its hardware. The clock counts
//! whole [`TICK`]s, so a wait begun late in a tick would see its first tick
//! turn after as little as no time: its limit is the time read at its start
//! plus its bound plus one tick, and a wait that fails fails one tick later
//! than its bound alone would say.

use core::num::NonZeroU8;

use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{Deadlines, DomainDuration, DomainInstant, Duration};
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;

/// The time of the boot's clock: the system timer's from its own zero, before the
/// image has a clock. Its instants lie 2^31 microseconds before the image's, so
/// the two do not compare.
#[derive(Debug)]
pub enum Boot {}

impl Deadlines for Boot {}

/// An instant of the boot's clock.
pub type BootInstant = DomainInstant<Boot>;

/// A named bound on the clock of `D`: a length its source gives, which every clock counts
/// alike.
const fn on_its_clock<D>(length: Duration) -> DomainDuration<D> {
    DomainDuration::from_micros(length.as_micros())
}

/// The unit of the clock a boot wait reads: one microsecond, the least
/// step its time can show.
pub const TICK: Duration = Duration::from_micros(1);

/// One named boot wait: what it waits for and the longest it may take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BootWait {
    name: &'static str,
    bound: Duration,
}

impl BootWait {
    /// A wait named `name` (the `wait=` word of a failure line) bounded by
    /// `bound`. A zero bound is refused with the wait's name.
    pub const fn new(name: &'static str, bound: Duration) -> Result<Self, WaitFailure> {
        if bound.is_zero() {
            return Err(WaitFailure::ZeroBound(name));
        }
        Ok(Self { name, bound })
    }

    /// The wait's name.
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// The longest the wait may take.
    pub const fn bound(self) -> Duration {
        self.bound
    }
}

/// How a step that has to come back is tried: so often, each time within its budget. All of it has an end that is known
/// where it is written, far below the watchdog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tries {
    pub times: NonZeroU8,
    pub each: BootBudget,
}

impl Tries {
    /// `step` until it succeeds, each time under a deadline of its own on `clock`.
    ///
    /// # Errors
    /// The last one's, where none did.
    #[inline(always)]
    pub fn until<T, E, C: Clock<D> + ?Sized, D: Deadlines>(
        self,
        clock: &C,
        mut step: impl FnMut(&BootDeadline<'_, C, D>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut answer = step(&BootDeadline::start(clock, self.each));
        for _ in 1..self.times.get() {
            if answer.is_ok() {
                break;
            }
            answer = step(&BootDeadline::start(clock, self.each));
        }
        answer
    }
}

/// The time the whole bring-up may take, below the armed RTC watchdog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BootBudget(Duration);

impl BootBudget {
    /// A budget of `budget`, or `None` unless it is nonzero and shorter than
    /// `watchdog`, the time the armed RTC watchdog leaves the boot.
    pub const fn below(budget: Duration, watchdog: Duration) -> Option<Self> {
        if budget.is_zero() || !budget.is_shorter_than(watchdog) {
            None
        } else {
            Some(Self(budget))
        }
    }

    /// The budget.
    pub const fn duration(self) -> Duration {
        self.0
    }

    /// Whether `wait` fits the budget at all; a chip checks its waits with
    /// it when it compiles.
    pub const fn admits(self, wait: BootWait) -> bool {
        !self.0.is_shorter_than(wait.bound)
    }
}

/// Why a boot wait ended without its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitFailure {
    /// The supplied wait bound is zero.
    ZeroBound(&'static str),
    /// The wait passed its own bound.
    TimedOut(&'static str),
    /// The boot deadline passed during the wait, or would pass during a
    /// fixed hold.
    DeadlineExceeded(&'static str),
}

impl WaitFailure {
    /// The `reason=` word of the failure line.
    pub fn reason(self) -> Text {
        match self {
            Self::ZeroBound(_) => text!("boot-wait-zero-bound"),
            Self::TimedOut(_) => text!("boot-wait-timeout"),
            Self::DeadlineExceeded(_) => text!("boot-deadline"),
        }
    }

    /// The name of the wait that failed.
    pub const fn wait(self) -> &'static str {
        match self {
            Self::ZeroBound(name) | Self::TimedOut(name) | Self::DeadlineExceeded(name) => name,
        }
    }
}

/// The one deadline of the boot, measured on `C`, whose domain it has: the boot's, or
/// another's where a program after the boot runs a boot's operation again by a clock of its
/// own.
pub struct BootDeadline<'clock, C: Clock<D> + ?Sized, D: Deadlines = Boot> {
    clock: &'clock C,
    end: DomainInstant<D>,
}

impl<C: Clock<D> + ?Sized, D: Deadlines> core::fmt::Debug for BootDeadline<'_, C, D> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("BootDeadline")
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

impl<'clock, C: Clock<D> + ?Sized, D: Deadlines> BootDeadline<'clock, C, D> {
    /// The clock it is measured on, for what keeps a moment of its own.
    pub const fn clock(&self) -> &'clock C {
        self.clock
    }

    /// Start the boot's deadline: `budget` from now on `clock`.
    pub fn start(clock: &'clock C, budget: BootBudget) -> Self {
        Self {
            clock,
            end: clock.now().saturating_add(on_its_clock(budget.duration())),
        }
    }

    /// The time left before the deadline.
    pub fn remaining(&self) -> Duration {
        let left = self.end.saturating_duration_since(self.clock.now());
        Duration::from_micros(left.as_micros())
    }

    /// Repeat `attempt` until it yields a value, failing once `wait`'s bound
    /// and one [`TICK`] (the least time the bound gives), or the deadline,
    /// have passed; the first attempt always runs, and so does
    /// one after either limit was seen. The bound is counted from this
    /// wait's own start, the end of a first attempt that found nothing: what ran
    /// before it is counted against the deadline alone.
    pub fn poll<T>(
        &self,
        wait: BootWait,
        mut attempt: impl FnMut() -> Option<T>,
    ) -> Result<T, WaitFailure> {
        self.carry(wait, (), |()| attempt().ok_or(()))
    }

    /// [`poll`](Self::poll) through a state: each attempt takes `state` and
    /// gives its next one, or the state back to be tried again, so a view a
    /// refusal returns is the next attempt's own. The same limits as
    /// [`poll`](Self::poll); a failure drops the state last refused.
    pub fn carry<T, U>(
        &self,
        wait: BootWait,
        state: T,
        attempt: impl FnMut(T) -> Result<U, T>,
    ) -> Result<U, WaitFailure> {
        self.carry_or_return(wait, state, attempt)
            .map_err(|(failure, _refused)| failure)
    }

    /// [`carry`](Self::carry) of a state that somebody has to have again: a failure gives the one
    /// last refused back with its reason.
    ///
    /// # Errors
    ///
    /// As [`poll`](Self::poll), with the state.
    pub fn carry_or_return<T, U>(
        &self,
        wait: BootWait,
        state: T,
        mut attempt: impl FnMut(T) -> Result<U, T>,
    ) -> Result<U, (WaitFailure, T)> {
        // What is ready at once is given without a look at the clock: it would be given
        // whatever the clock said. A start that runs thousands of short transactions
        // reads the clock for those alone that it waits for.
        let mut state = match attempt(state) {
            Ok(next) => return Ok(next),
            Err(refused) => refused,
        };
        // One tick more: the start's tick may be nearly over when it is read.
        let mut now = self.clock.now();
        let limit = now
            .saturating_add(on_its_clock(wait.bound))
            .saturating_add(on_its_clock(TICK));
        loop {
            state = match attempt(state) {
                Ok(next) => return Ok(next),
                Err(refused) => refused,
            };
            if now >= self.end {
                return Err((WaitFailure::DeadlineExceeded(wait.name), state));
            }
            if now >= limit {
                return Err((WaitFailure::TimedOut(wait.name), state));
            }
            now = self.clock.now();
        }
    }

    /// `wait` under this deadline, as a value a device's transaction uses
    /// once for each of its waits.
    pub const fn bounded(&self, wait: BootWait) -> BoundedWait<'_, 'clock, C, D> {
        BoundedWait {
            deadline: self,
            wait,
        }
    }

    /// Check the deadline between two blocks of `stretch`, work that holds
    /// the CPU without waiting for anything (a copy, a checksum): fails once
    /// the deadline has passed, so no more than one block runs past it.
    ///
    /// # Errors
    ///
    /// The deadline passed: [`WaitFailure::DeadlineExceeded`] names the
    /// stretch.
    pub fn check(&self, stretch: &'static str) -> Result<(), WaitFailure> {
        if self.clock.now() >= self.end {
            Err(WaitFailure::DeadlineExceeded(stretch))
        } else {
            Ok(())
        }
    }

    /// Hold for `wait`'s bound at least, and one [`TICK`] more at most: a fixed settle the
    /// source states (a PLL after its calibration, a regulator after its enable). Fails at
    /// once, without waiting, when the hold would end past the deadline.
    pub fn hold(&self, wait: BootWait) -> Result<(), WaitFailure> {
        let start = self.clock.now();
        // One tick more: the start's tick may be nearly over when it is read.
        let end = start
            .checked_add(on_its_clock(wait.bound))
            .and_then(|end| end.checked_add(on_its_clock(TICK)))
            .ok_or(WaitFailure::DeadlineExceeded(wait.name))?;
        if end > self.end {
            return Err(WaitFailure::DeadlineExceeded(wait.name));
        }
        // The hold is the busy-wait itself: the bootstrap has no executor
        // to yield to.
        while self.clock.now() < end {}
        Ok(())
    }
}

/// One named wait under the boot's deadline, given by value to a device
/// whose transaction waits several times: each use is one
/// [`BootDeadline::poll`], its bound counted from its own start.
pub struct BoundedWait<'deadline, 'clock, C: Clock<D> + ?Sized, D: Deadlines = Boot> {
    deadline: &'deadline BootDeadline<'clock, C, D>,
    wait: BootWait,
}

impl<C: Clock<D> + ?Sized, D: Deadlines> Clone for BoundedWait<'_, '_, C, D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C: Clock<D> + ?Sized, D: Deadlines> Copy for BoundedWait<'_, '_, C, D> {}

/// The boot's wait as a device's: each use one poll of this wait under the
/// deadline, counted from its own start.
impl<C: Clock<D> + ?Sized, D: Deadlines> oer_portable_time_contracts_settle::Wait
    for BoundedWait<'_, '_, C, D>
{
    type Exhausted = WaitFailure;
    fn until_idle(self, mut idle: impl FnMut() -> bool) -> Result<(), WaitFailure> {
        self.poll(|| idle().then_some(()))
    }
}

impl<C: Clock<D> + ?Sized, D: Deadlines> BoundedWait<'_, '_, C, D> {
    /// One wait: [`BootDeadline::poll`] of this wait, from now.
    ///
    /// # Errors
    ///
    /// The wait's bound or the deadline passed first.
    pub fn poll<T>(self, attempt: impl FnMut() -> Option<T>) -> Result<T, WaitFailure> {
        self.deadline.poll(self.wait, attempt)
    }
}
