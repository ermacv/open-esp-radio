#![no_std]
#![forbid(unsafe_code)]
//! The HIL timer facts service: targets loaded into a SYSTIMER comparator
//! whose enable (`CONF.TARGETn_WORK_EN`) and interrupt enable
//! (`INT_ENA.TARGETn_INT_ENA`) were written once at boot and never after.
//!
//! The image (`esp32s31-timer-facts`) runs every case on comparator 1 of
//! unit 0 on the boot hart, and, for the concurrent case, a loop on
//! comparator 2 on hart 1. An alarm is seen by polling `INT_RAW` against
//! the hart's cycle counter; every time is in that hart's cycles.
//!
//! Each trial of a case starts from a **reference alarm**: a target
//! [`REFERENCE_AHEAD`] ticks ahead of the counter, loaded once the previous
//! alarm was acknowledged, and seen at cycle `c_R`. The trial's targets are
//! counted from the reference's target `R`, and the cycle a target `X` is
//! expected at is `c_R + (X − R) × cycles / ticks`, with the rate the image
//! measured at boot ([`Calibrated`]). The reference and the trial's alarms
//! are seen by the same poll, so the poll's latency cancels.
//!
//! A trial writes its target's words before its act and, at the act, only
//! the load's strobe (`COMPn_LOAD`), except where a case writes words at
//! the act ([`Order`]); every offset is counted from the strobe, and the
//! first poll of `INT_RAW` follows the strobe with nothing between, except
//! in the short timer ([`Short`]), whose one read of the counter comes
//! first.
//!
//! The messages are shared by the image, which answers them, and the host
//! program, which sends them and decides.

use oer_portable_time_values::Duration;
use oer_portable_values_counter::{SignedTicks, Ticks};
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// The system timer whose counter the probe loads targets against.
pub enum Systimer {}
/// A span of its steps.
pub type Span = Ticks<Systimer, u64>;

/// The counter's steps in one microsecond.
///
/// SOURCE(esp32s31): ESP-IDF 4d80c1b2 `esp_hw_support/port/esp32s31/systimer.c`.
const STEPS_PER_MICROSECOND: u64 = 16;

/// The steps of `span`.
const fn steps(span: Duration) -> Span {
    Span::new(span.as_micros().saturating_mul(STEPS_PER_MICROSECOND))
}

/// A trial's reference target, ahead of the counter.
pub const REFERENCE_AHEAD: Span = steps(Duration::from_micros(10));
/// The standing target still ahead, after the reference.
pub const STANDING_AHEAD: Span = steps(Duration::from_micros(100));
/// When a trial acts (its strobe, unless the case places it), after the
/// reference: half way to the standing target.
pub const ACT_AFTER: Span = steps(Duration::from_micros(50));
/// Case a's later target: past the standing one.
pub const LATER_PAST_STANDING: Span = steps(Duration::from_micros(50));
/// Case a's earlier target: before the standing one, still ahead
/// of the counter by 25 µs when loaded.
pub const EARLIER_BEFORE_STANDING: Span = steps(Duration::from_micros(25));
/// Case b's target, after the reference's alarm: past the act.
pub const AFTER_ALARM_AHEAD: Span = steps(Duration::from_micros(50));
/// Case e′'s new target, past the act.
pub const APART_AHEAD: Span = steps(Duration::from_micros(50));
/// Case e′'s old low word, behind the counter's (a passed mixed value) or
/// past the new target's (one ahead).
pub const APART_LOW: Span = Span::new(1_000);
/// Case d′'s new target, from the standing one: past it (future) or
/// before it (behind the counter at the strobe).
pub const SWEEP_NEW: Span = steps(Duration::from_micros(10));
/// Hart 1's next target, from its previous one.
pub const LOOP_STEP: Span = steps(Duration::from_micros(2));
/// The window in which an alarm is counted, after the trial's last
/// target.
pub const WINDOW: Span = steps(Duration::from_micros(200));
/// How far an alarm may lie from its expected cycle and still be at it.
pub const TOLERANCE: Span = steps(Duration::from_micros(1));
/// The span of the boot's rate measurement.
pub const RATE_SPAN: Ticks<Systimer> = match steps(Duration::from_millis(10)).narrow() {
    Some(span) => span,
    None => panic!("the rate's span fits a word"),
};
/// The counter's width, in bits: a target's bits above it are dropped.
pub const COUNTER_BITS: u32 = 52;

/// The most trials one [`Run`] takes, so that an answer comes within the
/// console's patience.
pub const MOST_TRIALS: u16 = 250;
/// The most trials one [`Sweep`] or [`Short`] takes: its answer lists each.
pub const MOST_ATTEMPTS: usize = 8;

oer_protocols_host_link_wire::messages! {
    endpoint Calibrate = "timer-facts/calibrate" => Calibrated;
    topic Calibrated = "timer-facts/calibrated";
    endpoint Run = "timer-facts/run" => Ran;
    topic Ran = "timer-facts/ran";
    endpoint Sweep = "timer-facts/sweep" => Swept;
    topic Swept = "timer-facts/swept";
    endpoint Short = "timer-facts/short" => Shot;
    topic Shot = "timer-facts/shot";
    endpoint Far = "timer-facts/far" => Reached;
    topic Reached = "timer-facts/reached";
    endpoint Concurrent = "timer-facts/concurrent" => Looped;
    topic Looped = "timer-facts/looped";
    endpoint LevelWait = "timer-facts/level-wait" => LevelWaited;
    topic LevelWaited = "timer-facts/level-waited";
    endpoint LevelRestart = "timer-facts/level-restart" => LevelRestarted;
    topic LevelRestarted = "timer-facts/level-restarted";
    endpoint Words = "timer-facts/words" => WordsRead;
    topic WordsRead = "timer-facts/words-read";
}

/// Why an endpoint answered without acting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Refusal {
    /// The boot's rate measurement saw no alarm: no expected time exists.
    NoRate,
    /// More trials than [`MOST_TRIALS`] or [`MOST_ATTEMPTS`], or none.
    Trials,
    /// Hart 1's loop already runs.
    Running,
    /// Hart 1's loop does not run.
    NotRunning,
    /// Hart 1 did not answer within its bound.
    Hart1Silent,
    /// The counter's read did not verify.
    Unverified,
    /// The level's task did not answer: a restart of it was let go in its middle.
    LevelSilent,
}

/// The rate of two counters: `cycles` of the counter `C`, a hart's, between two alarms `ticks` of
/// the system timer apart. The one conversion of the probe and of its
/// scenario.
#[derive(Debug, Eq, PartialEq)]
pub struct Rate<C> {
    ticks: Ticks<Systimer>,
    cycles: Ticks<C>,
}

impl<C> Clone for Rate<C> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C> Copy for Rate<C> {}

impl<C> Rate<C> {
    /// `cycles` were counted over `ticks`.
    pub const fn new(ticks: Ticks<Systimer>, cycles: Ticks<C>) -> Self {
        Self { ticks, cycles }
    }

    /// The cycles of `span` at this rate, rounded down and at most a span's.
    #[must_use]
    pub fn cycles_of(self, span: Span) -> Ticks<C, u64> {
        self.of(span.count(), u128::from(self.ticks.count()))
    }

    /// The cycles of `quarters` quarter ticks, rounded down.
    #[must_use]
    pub fn cycles_of_quarters(self, quarters: u16) -> Ticks<C, u64> {
        self.of(
            u64::from(quarters),
            u128::from(self.ticks.count()).saturating_mul(4),
        )
    }

    /// The cycles of `steps`, of which `whole` make the counted cycles.
    fn of(self, steps: u64, whole: u128) -> Ticks<C, u64> {
        // A rate of no ticks has no cycles: the greatest span.
        u128::from(steps)
            .saturating_mul(u128::from(self.cycles.count()))
            .checked_div(whole)
            .and_then(|cycles| u64::try_from(cycles).ok())
            .map_or(Ticks::MAX, Ticks::new)
    }
}

/// The boot's rate: the cycles of [`RATE_SPAN`] between two alarms.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Calibrate;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Calibrated {
    Rate {
        ticks: u32,
        cycles: u32,
    },
    /// An alarm of the measurement did not come within its bound.
    Missed,
}

/// What a trial's load replaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Standing {
    /// The reference target, already reached and its alarm acknowledged.
    Reached,
    /// A target [`STANDING_AHEAD`] after the reference, still ahead.
    Ahead,
}

/// A case of single loads, `trials` times.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Run {
    pub case: Case,
    pub trials: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Case {
    /// a: over the standing target still ahead, at the act a later one.
    /// Expected: one alarm, at the later target.
    Later,
    /// a: as [`Self::Later`], the new target before the standing one.
    Earlier,
    /// b: over the reference, reached and acknowledged, a target
    /// [`AFTER_ALARM_AHEAD`] past the act. Expected: one alarm, at it.
    AfterAlarm,
    /// c′: a target `ticks` behind the counter at the strobe, over
    /// `over`. The expected cycle is the strobe's.
    Behind { ticks: u32, over: Standing },
    /// e′: a load that changes the high word.
    Apart(Apart),
}

/// e′: the standing target lies one high word ahead of the new target,
/// whose high word the load writes back. `mixed` is the value the new high
/// word makes with the old low one; `order` how the words are written.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Apart {
    pub mixed: Mixed,
    pub order: Order,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Mixed {
    /// The old low word [`APART_LOW`] behind the counter's.
    Passed,
    /// The old low word [`APART_LOW`] past the new target's.
    Ahead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Order {
    /// At the act: `TARGET1_HI`, `TARGET1_LO`, the strobe.
    HighFirst,
    /// At the act: `TARGET1_LO`, `TARGET1_HI`, the strobe.
    LowFirst,
    /// Both words written right after the standing target's load; at the
    /// act the strobe alone.
    Early,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Ran {
    Done(Tally),
    Refused(Refusal),
}

/// What the trials of a [`Run`] saw. An alarm is *at* the expected cycle
/// within [`TOLERANCE`], *early* when it comes before that.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Tally {
    pub trials: u16,
    /// Trials that could not act: the reference alarm did not come within
    /// its bound or the counter's read did not verify.
    pub lost: u16,
    /// Trials with an alarm before the strobe.
    pub before_strobe: u16,
    /// Trials with no alarm, one and more than one after the strobe.
    pub after_strobe: [u16; 3],
    /// Trials with an alarm after the strobe and early.
    pub early: u16,
    /// Trials with an alarm at the expected cycle.
    pub on_time: u16,
    /// The first alarm after the strobe, less the expected cycle.
    pub first: Spread,
    /// The alarm at the expected cycle, less it.
    pub at: Spread,
}

impl Tally {
    pub const EMPTY: Self = Self {
        trials: 0,
        lost: 0,
        before_strobe: 0,
        after_strobe: [0; 3],
        early: 0,
        on_time: 0,
        first: Spread::EMPTY,
        at: Spread::EMPTY,
    };
}

/// The least, the greatest and the sum of a measure over `count` samples.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Spread {
    pub count: u16,
    pub least: i32,
    pub most: i32,
    pub sum: i64,
}

impl Spread {
    pub const EMPTY: Self = Self {
        count: 0,
        least: i32::MAX,
        most: i32::MIN,
        sum: 0,
    };

    /// The spread with `sample` among its samples.
    #[must_use]
    pub const fn with<C>(self, sample: SignedTicks<C>) -> Self {
        let sample = sample.count();
        Self {
            count: self.count.saturating_add(1),
            least: if sample < self.least {
                sample
            } else {
                self.least
            },
            most: if sample > self.most {
                sample
            } else {
                self.most
            },
            sum: self.sum.saturating_add(sample as i64),
        }
    }
}

/// d′: the standing target ahead and a new one whose words are written
/// before the act; the strobe `offset` cycles from the standing target's
/// expected cycle, `trials` times.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Sweep {
    pub offset: i32,
    pub new: New,
    pub trials: u8,
}

/// Where case d′'s new target lies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum New {
    /// [`SWEEP_NEW`] past the standing target.
    Future,
    /// [`SWEEP_NEW`] before the standing target: behind the counter.
    Behind,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Swept {
    Done(heapless::Vec<Attempt, MOST_ATTEMPTS>),
    Refused(Refusal),
}

/// One trial of a [`Sweep`], as it happened. Cycles are counted from the
/// standing target's expected cycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Attempt {
    /// The reference alarm did not come.
    Lost,
    Made {
        /// The strobe: the offset the trial had.
        strobe: i32,
        /// Every alarm of the trial, before the strobe and after, at most
        /// the first two kept.
        alarms: u8,
        first: Option<i32>,
        second: Option<i32>,
    },
}

/// h: the short timer. Over `over`, a target that at the strobe lies
/// `quarters` quarter ticks ahead of the counter (behind when negative);
/// after the strobe one read of the counter, then the watch; `trials`
/// times.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Short {
    pub quarters: i16,
    pub over: Standing,
    pub trials: u8,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Shot {
    Done(heapless::Vec<Timed, MOST_ATTEMPTS>),
    Refused(Refusal),
}

/// One trial of a [`Short`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Timed {
    /// The reference alarm did not come, or a counter read did not verify.
    Lost,
    Made {
        /// The strobe, less the target's expected cycle.
        strobe: i32,
        /// The counter read after the strobe, less the target, in ticks:
        /// negative while the target is ahead of the read.
        read: i32,
        /// The alarms after the strobe, and the first one's cycle after the
        /// strobe.
        alarms: u8,
        first: Option<u32>,
    },
}

/// g′: over a target still ahead, a target `ahead` ticks past the counter,
/// its bits above [`COUNTER_BITS`] dropped.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Far {
    pub ahead: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Reached {
    /// An alarm within [`WINDOW`]: cycles from the strobe.
    AtOnce {
        latency: u32,
    },
    /// No alarm within the window.
    Waiting,
    Refused(Refusal),
}

/// f: hart 1's loop on comparator 2, started or stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Concurrent {
    Start,
    Stop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Looped {
    Started,
    /// Hart 1's counts: its loads, the alarms it saw, and its loads whose
    /// alarm did not come within its bound.
    Stopped {
        loads: u32,
        alarms: u32,
        missed: u32,
    },
    Refused(Refusal),
}

/// The most waits one [`LevelWait`] answers.
pub const LEVEL_WAITS: usize = 8;

/// `count` waits of `micros` each by the timer of a level's task between the handlers and the
/// executor: what a wait through its alarm's pend takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LevelWait {
    pub micros: u32,
    pub count: u8,
    pub withdraw: Withdraw,
}

/// What each wait does beside its own deadline: the control of the timer's
/// one deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum Withdraw {
    /// The wait alone.
    Alone,
    /// A wait of half the time asked first and kept: two alarms.
    Kept,
    /// A wait of half the time asked in one entry and let go in the next,
    /// before its deadline: one alarm, the deadline asked last.
    Dropped,
}

/// One wait of a [`LevelWait`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WaitSample {
    /// The wait on the system timer's clock, in microseconds.
    pub systimer_micros: u32,
    /// The wait on the hart's cycle counter, in cycles.
    pub cycles: u32,
    /// From the alarm's handler to the task's first statement after the
    /// wait, in cycles; none where the handler did not run in the wait.
    pub alarm_to_poll_cycles: Option<u32>,
    /// The alarm's handler's entries over the wait.
    pub alarms: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum LevelWaited {
    Waited(heapless::Vec<WaitSample, LEVEL_WAITS>),
    Refused(Refusal),
}

/// The level's task ended, retired and started again with what it gave back.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct LevelRestart {
    pub disabled: DisabledPend,
}

/// What the owner does while the retired line is disabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum DisabledPend {
    /// Nothing: the start finds the pending byte cleared.
    Without,
    /// The control: a pend stored while the line is disabled, which the
    /// enable then finds.
    With,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub enum LevelRestarted {
    /// The task's polls, each counted over a millisecond.
    Restarted {
        /// Behind a pend of the ended task's line, still enabled.
        late_polls: u32,
        /// Behind the second start.
        start_polls: u32,
    },
    Refused(Refusal),
}

/// The enables, read at the end of the run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct Words;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, Schema)]
pub struct WordsRead {
    /// `CONF.TARGET0..2_WORK_EN`.
    pub work: [bool; 3],
    /// `INT_ENA.TARGET0..2_INT_ENA`.
    pub interrupt: [bool; 3],
}

oer_protocols_host_link_device::service! {
    /// The timer facts' requests: each is a command the image's comparator
    /// owner runs.
    pub enum Request (observer = Observer, commands = Command, commander = Commander) {
        Calibrate(Calibrate) => command calibrate,
        Run(Run) => command run,
        Sweep(Sweep) => command sweep,
        Short(Short) => command short,
        Far(Far) => command far,
        Concurrent(Concurrent) => command concurrent,
        LevelWait(LevelWait) => command level_wait,
        LevelRestart(LevelRestart) => command level_restart,
        Words(Words) => command words,
    }
}

#[cfg(test)]
mod tests;
