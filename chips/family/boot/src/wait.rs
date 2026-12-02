//! Named boot waits under one boot deadline.
//!
//! The bootstrap runs before any executor: it polls the hardware. Each poll
//! is a [`BootWait`], a name and a bound the chip takes from its source, and
//! every wait runs under one [`BootDeadline`] whose [`BootBudget`] lies below
//! the RTC watchdog the bootloader armed. A wait ends with its value, or with
//! a [`WaitFailure`] naming it: past its own bound, or past the deadline.
//!
//! Like `oer-portable-settle`, a poll reads the time before each attempt and
//! runs one attempt after the limit was seen, so an interrupt between an
//! attempt and the time check never fails a wait whose hardware completed
//! meanwhile.

use oer_portable_clock::Clock;
use oer_portable_time::{Duration, Instant};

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
        if bound.as_micros() == 0 {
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

/// The time the whole bring-up may take, below the armed RTC watchdog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BootBudget(Duration);

impl BootBudget {
    /// A budget of `budget`, or `None` unless it is nonzero and shorter than
    /// `watchdog`, the time the armed RTC watchdog leaves the boot.
    pub const fn below(budget: Duration, watchdog: Duration) -> Option<Self> {
        if budget.as_micros() == 0 || budget.as_micros() >= watchdog.as_micros() {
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
        wait.bound.as_micros() <= self.0.as_micros()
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
    pub const fn reason(self) -> &'static str {
        match self {
            Self::ZeroBound(_) => "boot-wait-zero-bound",
            Self::TimedOut(_) => "boot-wait-timeout",
            Self::DeadlineExceeded(_) => "boot-deadline",
        }
    }

    /// The name of the wait that failed.
    pub const fn wait(self) -> &'static str {
        match self {
            Self::ZeroBound(name) | Self::TimedOut(name) | Self::DeadlineExceeded(name) => name,
        }
    }
}

/// A named wait under the boot's deadline, not opened yet: the one
/// transaction that takes it by value opens it, so its window serves that
/// transaction alone.
pub struct Opening<'window, 'clock, C: Clock + ?Sized> {
    deadline: &'window BootDeadline<'clock, C>,
    wait: BootWait,
}

impl<'window, 'clock, C: Clock + ?Sized> Opening<'window, 'clock, C> {
    /// Open the window ([`BootDeadline::window`]) and lend it to `body`.
    pub fn open<R>(self, body: impl FnOnce(&mut BootWindow<'window, 'clock, C>) -> R) -> R {
        self.deadline.window(self.wait, body)
    }
}

/// One named wait's bound, opened once, under the boot's deadline: several
/// polls draw on it, and one attempt in all runs after a limit was seen. It
/// lives in the frame of [`BootDeadline::window`], which lends it to one
/// body.
pub struct BootWindow<'window, 'clock, C: Clock + ?Sized> {
    deadline: &'window BootDeadline<'clock, C>,
    wait: BootWait,
    limit: Instant,
    /// The failure the window ended with, once an attempt has run after a
    /// limit was seen: a later poll refuses with it, without an attempt.
    ended: Option<WaitFailure>,
}

impl<C: Clock + ?Sized> BootWindow<'_, '_, C> {
    /// Repeat `attempt` until it yields a value, failing once the window's
    /// bound or the deadline has passed. The first attempt runs unless an
    /// earlier poll has ended the window; the attempt that follows a seen
    /// limit is the window's last, whichever poll runs it.
    pub fn poll<T>(&mut self, mut attempt: impl FnMut() -> Option<T>) -> Result<T, WaitFailure> {
        if let Some(failure) = self.ended {
            return Err(failure);
        }
        loop {
            let now = self.deadline.clock.now();
            self.ended = if now >= self.deadline.end {
                Some(WaitFailure::DeadlineExceeded(self.wait.name))
            } else if now >= self.limit {
                Some(WaitFailure::TimedOut(self.wait.name))
            } else {
                None
            };
            if let Some(value) = attempt() {
                return Ok(value);
            }
            if let Some(failure) = self.ended {
                return Err(failure);
            }
        }
    }
}

/// The one deadline of the boot, measured on `C`.
pub struct BootDeadline<'clock, C: Clock + ?Sized> {
    clock: &'clock C,
    end: Instant,
}

impl<C: Clock + ?Sized> core::fmt::Debug for BootDeadline<'_, C> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("BootDeadline")
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

impl<'clock, C: Clock + ?Sized> BootDeadline<'clock, C> {
    /// Start the boot's deadline: `budget` from now on `clock`.
    pub fn start(clock: &'clock C, budget: BootBudget) -> Self {
        Self {
            clock,
            end: clock.now().saturating_add(budget.duration()),
        }
    }

    /// The time left before the deadline.
    pub fn remaining(&self) -> Duration {
        self.end.saturating_duration_since(self.clock.now())
    }

    /// Repeat `attempt` until it yields a value, failing once `wait`'s bound
    /// or the deadline has passed; the first attempt always runs, and so does
    /// one after either limit was seen. It is a window used once.
    pub fn poll<T>(
        &self,
        wait: BootWait,
        attempt: impl FnMut() -> Option<T>,
    ) -> Result<T, WaitFailure> {
        self.window(wait, |window| window.poll(attempt))
    }

    /// `wait`, to be opened by the transaction that takes it.
    pub const fn opening(&self, wait: BootWait) -> Opening<'_, 'clock, C> {
        Opening {
            deadline: self,
            wait,
        }
    }

    /// Open `wait`'s window, its bound taken from now, and lend it to
    /// `body`: every poll of the body draws on the one bound and the one
    /// deadline.
    pub fn window<'window, R>(
        &'window self,
        wait: BootWait,
        body: impl FnOnce(&mut BootWindow<'window, 'clock, C>) -> R,
    ) -> R {
        let limit = self.clock.now().saturating_add(wait.bound);
        body(&mut BootWindow {
            deadline: self,
            wait,
            limit,
            ended: None,
        })
    }

    /// Hold for exactly `wait`'s bound: a fixed settle the source states
    /// (a PLL after its calibration, a regulator after its enable). Fails at
    /// once, without waiting, when the hold would end past the deadline.
    pub fn hold(&self, wait: BootWait) -> Result<(), WaitFailure> {
        let start = self.clock.now();
        let end = start
            .checked_add(wait.bound)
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
