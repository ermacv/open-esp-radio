//! The read of the system timer's counter, which every context makes: strobe
//! the latch of unit zero, wait the short settle until the latched value is
//! valid, then read LO, HI, LO until the two LO reads agree with the latch
//! still valid.
//!
//! Every context strobes the same latch, without a lock: a strobe from a
//! context that preempts a read relatches a newer count, and the reader that
//! was preempted then sees its two LO reads differ, or the latch invalid,
//! and reads again. A verified read therefore returns one count the counter
//! held after the read began, and a read that starts after another returned
//! returns a count no smaller.
//!
//! The value registers change only when a copy completes, and copies
//! complete in the order of their strobes, so each register read sees a
//! word of the newest completed copy. When preempting strobes keep a read
//! from agreeing for all its rounds, the read is unverified and names a
//! floor instead: a count between two copies it saw, which no earlier read
//! exceeds and no later read undercuts.
//!
//! Two harts read the latch at once: their strobes and reads interleave
//! access by access, not as whole reads. The argument above holds for that
//! too, since it uses only these properties of the latch: copies complete
//! in strobe order with counts that never decrease, each value-register read
//! sees a word of the newest completed copy, VALID reads false while a
//! hart's own strobe has not completed, and one hart's strobe reaches the
//! latch before its next read of it. These are the same model's assumptions
//! as for one hart. No reading of four million, two harts at the latch without
//! rest, was out of its place (SOURCE(esp32s31):
//! `HW_S31_SYSTIMER_TWO_HARTS_20261225`). A
//! verified read returns one whole copy that completed during the read,
//! whichever hart strobed it; a read that starts after another returned, on
//! either hart, returns no less. What
//! changes is the round bound: another hart can strobe between any two
//! accesses, without preempting, so a read can end unverified under
//! cross-hart contention alone; its floor keeps time monotonic. The host
//! tests run both harts' reads under seeded and alternating schedules, with
//! queued and absorbed strobes.
//!
//! SOURCE(esp32s31): ESP-IDF 4d59230d `esp_hal_systimer/systimer_hal.c`
//! (`systimer_hal_get_counter_value`: update, wait for valid, LO/HI/LO) and
//! esp-hal 1f646c5 `timer/systimer.rs` (`Unit::read_count`).

use core::num::NonZeroU64;

use oer_portable_time_values::Duration;
use oer_portable_values_counter::{Reading, Ticks};

/// The system timer's counter, by whose name its readings are told from another counter's.
pub enum Stepped {}
/// Where its counter stands. It has 52 bits, which it fills in years, so of two readings the
/// greater is the later.
pub type Count = Reading<Stepped, u64>;
/// A span of its steps.
pub type Counts = Ticks<Stepped, u64>;

/// The counter's rate: its steps in one microsecond, a whole number of them. A time of its
/// reading is then one division by a constant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rate(NonZeroU64);

impl Rate {
    /// `STEPS` in a microsecond, checked where it is monomorphized.
    ///
    /// ```compile_fail,E0080
    /// let still = oer_ip_espressif_systimer_access_order::Rate::constant::<0>();
    /// # let _ = still;
    /// ```
    pub const fn constant<const STEPS: u64>() -> Self {
        const {
            match NonZeroU64::new(STEPS) {
                Some(steps) => Self(steps),
                None => panic!("a microsecond is a step of the counter or more"),
            }
        }
    }

    /// The steps of one microsecond.
    pub const fn micro(self) -> Counts {
        Counts::new(self.0.get())
    }

    /// How long the counter had counted at `at`, from its zero, in whole microseconds.
    pub fn counted(self, at: Count) -> Duration {
        Duration::from_micros(at.count() / self.0)
    }

    /// Where the counter stands once it has counted `span`, or its last reading for a longer
    /// one.
    pub const fn at(self, span: Duration) -> Count {
        Count::new(span.as_micros().saturating_mul(self.0.get()))
    }
}

/// The counter's latch never became valid within its settle bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LatchStuck;

/// A read exhausted its rounds; its floor preserves monotonic time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unverified {
    /// A count no earlier read exceeds and no later read undercuts.
    pub floor: Count,
}

/// The counter latch of system timer unit zero, shared by every context.
pub trait CounterLatch {
    /// The rate of its counter.
    const RATE: Rate;
    /// Strobe the latch: copy the count into the value registers.
    fn update(&self);
    /// Whether the latched value is synchronized and valid.
    fn valid(&self) -> bool;
    /// The latched count's high bits.
    fn high(&self) -> u32;
    /// The latched count's low 32 bits.
    fn low(&self) -> u32;
}

/// The polls of the valid flag one latch may take: the copy crosses into
/// the 16 MHz counter domain in a few of its cycles, well inside the 20 µs a
/// named settle may last at any CPU clock.
pub const LATCH_SETTLE_POLLS: u32 = 64;

/// The LO/HI/LO rounds one read may take: each further round needs a strobe
/// from a preempting context between two of its reads.
pub const READ_ROUNDS: u32 = 16;
const _: () = {
    if READ_ROUNDS == 0 {
        panic!("a read takes at least one round");
    }
};

/// Wait the latch's settle: whether its value turned valid within the bound.
fn settle(latch: &impl CounterLatch) -> bool {
    (0..LATCH_SETTLE_POLLS).any(|_| latch.valid())
}

/// Strobe the latch once and check that it settles within its bound: the
/// check the timer's start makes, before any
/// context reads the time.
///
/// # Errors
///
/// [`LatchStuck`] when the latch never turns valid.
pub fn check(latch: &impl CounterLatch) -> Result<(), LatchStuck> {
    latch.update();
    if settle(latch) {
        Ok(())
    } else {
        Err(LatchStuck)
    }
}

fn join(high: u32, low: u32) -> Count {
    Count::new(u64::from(high) << 32 | u64::from(low))
}

/// The counter now: a verified read, or the floor of one that strobes kept from verifying,
/// which is no smaller than any earlier reading and no larger than any later one.
pub fn count(latch: &impl CounterLatch) -> Count {
    read(latch).unwrap_or_else(|unverified| unverified.floor)
}

/// The counter's current value, read whole: one copy's LO, HI, LO
/// with the two LO reads equal, after a settle that saw the latch valid and
/// with the latch still valid after them. It never waits longer than its
/// bounds: the latch settles within [`LATCH_SETTLE_POLLS`] ([`check`]
/// proved it when the system timer was taken), and each further round needs
/// a strobe from a preempting context.
///
/// # Errors
///
/// [`Unverified`], with its floor, when no round of [`READ_ROUNDS`]
/// verified a count.
pub fn read(latch: &impl CounterLatch) -> Result<Count, Unverified> {
    latch.update();
    // Once a settle saw the latch valid, every later copy belongs to a strobe
    // made after this read began.
    let mut fresh = settle(latch);
    let mut low = latch.low();
    let mut round = (low, 0, low);
    for _ in 0..READ_ROUNDS {
        let high = latch.high();
        let again = latch.low();
        if fresh && again == low && latch.valid() {
            return Ok(join(high, low));
        }
        round = (low, high, again);
        // A preempting context relatched the counter meanwhile: wait for
        // its copy and read the newer count.
        fresh |= settle(latch);
        low = latch.low();
    }
    let (first, high, last) = round;
    // The two LO reads came from copies less than 2^32 ticks apart: an LO
    // no smaller is the same HI, so the first copy is whole; a smaller one
    // crossed a 2^32 boundary, which the HI read after it names.
    let floor = if last >= first {
        join(high, first)
    } else {
        join(latch.high(), 0)
    };
    Err(Unverified { floor })
}

/// The load of the counter, which one owner has.
pub trait CounterLoad {
    /// The counter stands at `at` from here.
    fn load(&mut self, at: Count);
}

/// What became of a [`forward`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Forwarded {
    Moved,
    /// The span was shorter than [`LEAST_FORWARD`], and the counter was let alone.
    TooShort,
}

/// The shortest span that the counter is moved by: far longer than the counter goes on between its last reading and
/// its load, so that no reader sees it behind an earlier reading.
pub const LEAST_FORWARD: Duration = Duration::from_micros(100);

/// The counter of `latch` forward by `span`: a time that passed while it stood. It is given a span and no count, and
/// never goes back. It loses the few steps that it makes between its reading and its load.
///
/// An alarm whose target the counter jumps over is raised by it, once (SOURCE(esp32s31):
/// `HW_S31_SLEPT_TIME_GIVEN_BACK_20270102`).
///
/// Nobody else reads or strobes the latch meanwhile, and no interrupt comes between: the caller holds both harts.
pub fn forward<L: CounterLatch>(
    latch: &L,
    counter: &mut impl CounterLoad,
    span: Duration,
) -> Forwarded {
    if span < LEAST_FORWARD {
        return Forwarded::TooShort;
    }
    let steps = Counts::new(span.as_micros().saturating_mul(L::RATE.micro().count()));
    counter.load(Count::new(
        count(latch).count().saturating_add(steps.count()),
    ));
    Forwarded::Moved
}

#[cfg(test)]
mod tests;
