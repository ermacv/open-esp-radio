//! One light sleep of the HP system until an LP-timer target.
//!
//! [`sleep_until`] writes the PMU's sleep state for a sleep that powers no
//! domain down, arms the LP main timer's first target as the only wake
//! source, requests sleep and reads the outcome. The PMU stalls the CPU
//! inside the outcome poll; the poll is the sleep itself, the idle path's
//! counterpart of a wait for interrupt, and the LP timer bounds it: no
//! outcome by the request's bound is [`SleepError::NoOutcome`].
//!
//! The caller masks interrupts around the call: a pending interrupt does not
//! wake the HP system, since only the LP timer is a wake source, and no
//! handler runs between the request and the outcome.

use oer_portable_values_counter::{Reading, Ticks};

use crate::Access;

#[cfg(test)]
mod tests;

/// The slow clock, which the LP main timer counts.
pub enum SlowClock {}
/// Where the LP main timer stands, or a target of it.
pub type Count = Reading<SlowClock, u64>;
/// A span of its steps.
pub type Counts = Ticks<SlowClock, u64>;

/// The LP main timer's width: no reading and no target lies beyond it. At its rate it fills
/// it in some sixty years, so of two readings the greater is the later.
pub const COUNTER_BITS: u32 = 48;

/// Whether the timer holds `at`.
const fn holds(at: Count) -> bool {
    at.count() >> COUNTER_BITS == 0
}

/// The HP system's functional and bus clock gates while it sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SleepClocks {
    /// Every gate the sleep state controls stays open: only the CPU stalls.
    Running,
    /// Every gate the sleep state controls closes.
    Gated,
}

/// One sleep: when it ends and how long the outcome may take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SleepRequest {
    /// The LP-timer count that wakes the HP system.
    pub wake_at: Count,
    /// The count after which a missing outcome is
    /// [`SleepError::NoOutcome`]; it lies after `wake_at`.
    pub give_up_after: Count,
    /// The clock gates while the HP system sleeps.
    pub clocks: SleepClocks,
}

/// The PMU's wake-cause word, for the record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakeCauses(pub u32);

/// The PMU's reject-cause word, for the record: its bits are not the wake causes'.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RejectCauses(pub u32);

/// What wakes the HP system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeBy {
    /// The LP main timer's first target, alone.
    Timer,
    Nothing,
}

/// What ended the sleep request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The HP system slept and a wake source woke it.
    Woke { causes: WakeCauses },
    /// A reject source refused the request before the HP system slept.
    Rejected { causes: RejectCauses },
}

/// A sleep request that ended with an outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slept {
    /// What ended it.
    pub outcome: Outcome,
    /// The LP-timer count just before the request.
    pub requested: Count,
    /// The LP-timer count just after the outcome.
    pub resumed: Count,
}

/// Why a sleep request ended without an outcome; the wake source is
/// disabled and the status acknowledged again on every error after the
/// request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SleepError {
    /// The request's bound does not lie after its target; nothing was
    /// written.
    Bound,
    /// The target lies within the minimum sleep of the current count;
    /// nothing was written.
    TooSoon {
        /// The count when the request was checked.
        now: Count,
        /// The request's target.
        wake_at: Count,
    },
    /// The target or the bound lies beyond the counter; nothing was written.
    BeyondCounter,
    /// The PMU reported neither a wake nor a reject by the request's bound.
    NoOutcome {
        /// The count that passed the bound.
        now: Count,
    },
}

/// The PMU's raw sleep outcome, read without acknowledgement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawOutcome {
    /// Neither status is raised: the PMU is not through with the request.
    Pending,
    /// A wake source woke the HP system.
    Woke,
    /// A reject source refused the request.
    Rejected,
    /// Both statuses are raised.
    WokeAndRejected,
}

/// Outcome polls between two readings of the LP timer.
///
/// The PMU stalls the CPU within a few polls of the request; the timer is
/// read only while it has not, so the poll does not keep the LP bus busy
/// while the PMU enters sleep.
pub const POLLS_PER_TIMER_READ: u32 = 256;

/// The PMU's sleep request and the LP main timer, one register operation
/// per method.
pub trait Registers {
    /// The fewest counts from the check of the current one to
    /// the target: the minimum sleep the waits configure and the entry's
    /// own time.
    fn min_sleep(&self) -> Counts;

    /// Write the sleep state: no domain powered down, the PLLs and the main
    /// crystal off and the regulators at a sleep's output; `clocks` selects the clock gates.
    fn configure_state(&mut self, access: Access<'_>, clocks: SleepClocks);
    /// Write the sleep's waits: the minimum sleep and the analog, power,
    /// crystal and PLL waits.
    fn configure_waits(&mut self, access: Access<'_>);
    /// Capture the LP main timer's counter.
    fn capture_rtc(&mut self, access: Access<'_>);
    /// The counter the last capture took.
    fn captured_rtc(&self, access: Access<'_>) -> Count;
    /// Acknowledge the first target's wake status.
    fn acknowledge_rtc_wake(&mut self, access: Access<'_>);
    /// Whether the first target's wake status is raised, without
    /// acknowledgement.
    fn rtc_wake_pending(&mut self, access: Access<'_>) -> bool;
    /// Write the first target and enable it.
    fn arm_rtc_target(&mut self, access: Access<'_>, at: Count);
    /// Make `by` the only wake source.
    fn select_wake(&mut self, access: Access<'_>, by: WakeBy);
    /// Disable sleep rejection.
    fn disable_reject(&mut self, access: Access<'_>);
    /// Acknowledge the raw wake and reject status and the reject cause.
    fn acknowledge_outcome(&mut self, access: Access<'_>);
    /// Request sleep.
    fn request_sleep(&mut self, access: Access<'_>);
    /// The raw wake and reject status.
    fn outcome(&mut self, access: Access<'_>) -> RawOutcome;
    /// The PMU's wake-cause word.
    fn wake_causes(&self, access: Access<'_>) -> WakeCauses;
    /// The PMU's reject-cause word.
    fn reject_causes(&self, access: Access<'_>) -> RejectCauses;
}

/// The LP timer's current count.
pub fn now<R: Registers>(registers: &mut R) -> Count {
    registers.capture_rtc(Access::new());
    registers.captured_rtc(Access::new())
}

/// Whether `at` is later than `than`, on a counter that does not come round.
const fn is_later(at: Count, than: Count) -> bool {
    at.count() > than.count()
}

/// Arm the LP timer's first target at `at` without sleeping and wait for
/// its wake status: the count it was seen at.
///
/// It shows that the counter runs and the target raises the status the
/// PMU wakes on, before any sleep depends on it. No outcome by
/// `give_up_after` is [`SleepError::NoOutcome`]; the status is acknowledged
/// again either way.
pub fn check_timer<R: Registers>(
    registers: &mut R,
    at: Count,
    give_up_after: Count,
) -> Result<Count, SleepError> {
    if !is_later(give_up_after, at) {
        return Err(SleepError::Bound);
    }
    if !holds(give_up_after) {
        return Err(SleepError::BeyondCounter);
    }
    let start = now(registers);
    if !is_later(at, start) {
        return Err(SleepError::TooSoon {
            now: start,
            wake_at: at,
        });
    }
    registers.acknowledge_rtc_wake(Access::new());
    registers.arm_rtc_target(Access::new(), at);
    let fired = wait_timer(registers, give_up_after);
    registers.acknowledge_rtc_wake(Access::new());
    fired
}

/// Poll the first target's wake status; read the LP timer every
/// [`POLLS_PER_TIMER_READ`] polls and give up once it passes
/// `give_up_after`.
fn wait_timer<R: Registers>(registers: &mut R, give_up_after: Count) -> Result<Count, SleepError> {
    let mut polls: u32 = 0;
    loop {
        if registers.rtc_wake_pending(Access::new()) {
            return Ok(now(registers));
        }
        polls = polls.wrapping_add(1);
        if polls.is_multiple_of(POLLS_PER_TIMER_READ) {
            let current = now(registers);
            if is_later(current, give_up_after) {
                return Err(SleepError::NoOutcome { now: current });
            }
        }
    }
}

/// Write all that `request` takes, and ask for nothing: what stands then is what a sleep would begin from.
pub fn prepare<R: Registers>(registers: &mut R, request: SleepRequest) {
    registers.configure_state(Access::new(), request.clocks);
    registers.configure_waits(Access::new());
    registers.disable_reject(Access::new());
    registers.acknowledge_outcome(Access::new());
    registers.acknowledge_rtc_wake(Access::new());
    registers.arm_rtc_target(Access::new(), request.wake_at);
    registers.select_wake(Access::new(), WakeBy::Timer);
}

/// Sleep until the LP timer reaches `request.wake_at`, or until a reject.
///
/// A reject is an [`Outcome`], not an error: the HP system did not sleep
/// and the caller may retry. When the HP system both woke and was refused,
/// the reject is reported, as the vendor's sleep finish reports it.
pub fn sleep_until<R: Registers>(
    registers: &mut R,
    request: SleepRequest,
) -> Result<Slept, SleepError> {
    if !is_later(request.give_up_after, request.wake_at) {
        return Err(SleepError::Bound);
    }
    if !holds(request.give_up_after) {
        return Err(SleepError::BeyondCounter);
    }
    let requested = now(registers);
    // A minimum that ends beyond the counter lies behind every target it holds.
    let earliest = requested.after(registers.min_sleep());
    if !is_later(request.wake_at, earliest) {
        return Err(SleepError::TooSoon {
            now: requested,
            wake_at: request.wake_at,
        });
    }
    prepare(registers, request);
    registers.request_sleep(Access::new());
    let outcome = poll(registers, request.give_up_after);
    let resumed = now(registers);
    registers.select_wake(Access::new(), WakeBy::Nothing);
    registers.acknowledge_outcome(Access::new());
    registers.acknowledge_rtc_wake(Access::new());
    Ok(Slept {
        outcome: outcome?,
        requested,
        resumed,
    })
}

/// Poll the outcome; read the LP timer every [`POLLS_PER_TIMER_READ`]
/// polls and give up once it passes `give_up_after`.
fn poll<R: Registers>(registers: &mut R, give_up_after: Count) -> Result<Outcome, SleepError> {
    let mut polls: u32 = 0;
    loop {
        match registers.outcome(Access::new()) {
            RawOutcome::Rejected | RawOutcome::WokeAndRejected => {
                return Ok(Outcome::Rejected {
                    causes: registers.reject_causes(Access::new()),
                });
            }
            RawOutcome::Woke => {
                return Ok(Outcome::Woke {
                    causes: registers.wake_causes(Access::new()),
                });
            }
            RawOutcome::Pending => {}
        }
        polls = polls.wrapping_add(1);
        if polls.is_multiple_of(POLLS_PER_TIMER_READ) {
            let current = now(registers);
            if is_later(current, give_up_after) {
                return Err(SleepError::NoOutcome { now: current });
            }
        }
    }
}
