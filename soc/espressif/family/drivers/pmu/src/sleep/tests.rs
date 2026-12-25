//! The sleep sequence over a model of the PMU and the LP timer.

extern crate std;
use std::vec::Vec;

use super::{
    COUNTER_BITS, Count, Counts, Outcome, POLLS_PER_TIMER_READ, RawOutcome, Registers,
    RejectCauses, SleepClocks, SleepError, SleepRequest, Slept, WakeBy, WakeCauses, check_timer,
    sleep_until,
};
use crate::Access;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    State(SleepClocks),
    Waits,
    Capture,
    AckRtc,
    Arm(u64),
    Wake(WakeBy),
    NoReject,
    AckOutcome,
    Request,
    Outcome,
    Pending,
}

/// What the model PMU answers to a request.
#[derive(Clone, Copy)]
enum Answer {
    /// The LP timer reaches the target after `polls` outcome polls.
    WakeAfter {
        polls: u32,
    },
    Reject,
    Never,
}

struct Model {
    ops: Vec<Op>,
    /// The counter every capture advances by one.
    counter: u64,
    answer: Answer,
    requested: bool,
    polls: u32,
    /// The armed target.
    armed: Option<u64>,
    /// The target never raises its status.
    dead_timer: bool,
}

const WAKE_CAUSES: WakeCauses = WakeCauses(1 << 13);
const REJECT_CAUSES: RejectCauses = RejectCauses(1 << 22);

impl Model {
    fn new(counter: u64, answer: Answer) -> Self {
        Self {
            ops: Vec::new(),
            counter,
            answer,
            requested: false,
            polls: 0,
            armed: None,
            dead_timer: false,
        }
    }
}

impl Registers for Model {
    fn min_sleep(&self) -> Counts {
        Counts::new(10)
    }
    fn configure_state(&mut self, _: Access<'_>, clocks: SleepClocks) {
        self.ops.push(Op::State(clocks));
    }
    fn configure_waits(&mut self, _: Access<'_>) {
        self.ops.push(Op::Waits);
    }
    fn capture_rtc(&mut self, _: Access<'_>) {
        self.ops.push(Op::Capture);
        self.counter += 1;
    }
    fn captured_rtc(&self, _: Access<'_>) -> Count {
        Count::new(self.counter)
    }
    fn acknowledge_rtc_wake(&mut self, _: Access<'_>) {
        self.ops.push(Op::AckRtc);
    }
    fn rtc_wake_pending(&mut self, _: Access<'_>) -> bool {
        self.ops.push(Op::Pending);
        !self.dead_timer && self.armed.is_some_and(|at| self.counter >= at)
    }
    fn arm_rtc_target(&mut self, _: Access<'_>, at: Count) {
        self.ops.push(Op::Arm(at.count()));
        self.armed = Some(at.count());
    }
    fn select_wake(&mut self, _: Access<'_>, by: WakeBy) {
        self.ops.push(Op::Wake(by));
    }
    fn disable_reject(&mut self, _: Access<'_>) {
        self.ops.push(Op::NoReject);
    }
    fn acknowledge_outcome(&mut self, _: Access<'_>) {
        self.ops.push(Op::AckOutcome);
    }
    fn request_sleep(&mut self, _: Access<'_>) {
        self.ops.push(Op::Request);
        self.requested = true;
    }
    fn outcome(&mut self, _: Access<'_>) -> RawOutcome {
        self.ops.push(Op::Outcome);
        assert!(self.requested, "the outcome is read only after the request");
        self.polls += 1;
        match self.answer {
            Answer::WakeAfter { polls } if self.polls >= polls => RawOutcome {
                woke: true,
                rejected: false,
            },
            Answer::Reject => RawOutcome {
                woke: true,
                rejected: true,
            },
            _ => RawOutcome::default(),
        }
    }
    fn wake_causes(&self, _: Access<'_>) -> WakeCauses {
        WAKE_CAUSES
    }
    fn reject_causes(&self, _: Access<'_>) -> RejectCauses {
        REJECT_CAUSES
    }
}

fn request(wake_at: u64, give_up_after: u64) -> SleepRequest {
    SleepRequest {
        wake_at: Count::new(wake_at),
        give_up_after: Count::new(give_up_after),
        clocks: SleepClocks::Running,
    }
}

#[test]
fn a_sleep_configures_arms_requests_and_cleans_up_in_order() {
    let mut model = Model::new(100, Answer::WakeAfter { polls: 3 });
    let slept = sleep_until(&mut model, request(1_000, 2_000)).unwrap();
    assert_eq!(
        slept,
        Slept {
            outcome: Outcome::Woke {
                causes: WAKE_CAUSES
            },
            requested: Count::new(101),
            resumed: Count::new(102),
        }
    );
    assert_eq!(
        model.ops,
        [
            Op::Capture,
            Op::State(SleepClocks::Running),
            Op::Waits,
            Op::NoReject,
            Op::AckOutcome,
            Op::AckRtc,
            Op::Arm(1_000),
            Op::Wake(WakeBy::Timer),
            Op::Request,
            Op::Outcome,
            Op::Outcome,
            Op::Outcome,
            Op::Capture,
            Op::Wake(WakeBy::Nothing),
            Op::AckOutcome,
            Op::AckRtc,
        ]
    );
}

#[test]
fn a_reject_is_an_outcome_and_wins_over_a_wake() {
    let mut model = Model::new(0, Answer::Reject);
    let slept = sleep_until(&mut model, request(1_000, 2_000)).unwrap();
    assert_eq!(
        slept.outcome,
        Outcome::Rejected {
            causes: REJECT_CAUSES
        }
    );
    assert_eq!(model.ops.last(), Some(&Op::AckRtc));
}

#[test]
fn a_target_within_the_minimum_sleep_writes_nothing() {
    // The capture reads 101; the minimum sleep reaches 111.
    let mut model = Model::new(100, Answer::Never);
    assert_eq!(
        sleep_until(&mut model, request(111, 2_000)),
        Err(SleepError::TooSoon {
            now: Count::new(101),
            wake_at: Count::new(111),
        })
    );
    assert_eq!(model.ops, [Op::Capture]);
}

#[test]
fn a_bound_before_the_target_writes_nothing() {
    let mut model = Model::new(0, Answer::Never);
    assert_eq!(
        sleep_until(&mut model, request(1_000, 1_000)),
        Err(SleepError::Bound)
    );
    assert!(model.ops.is_empty());
}

#[test]
fn no_outcome_by_the_bound_is_an_error_and_disables_the_wake() {
    // Each timer read advances the model counter by one: the bound passes
    // after a few reads, each after `POLLS_PER_TIMER_READ` polls.
    let mut model = Model::new(0, Answer::Never);
    assert_eq!(
        sleep_until(&mut model, request(20, 22)),
        Err(SleepError::NoOutcome {
            now: Count::new(23)
        })
    );
    let polls = model.ops.iter().filter(|op| **op == Op::Outcome).count();
    assert_eq!(polls, 22 * POLLS_PER_TIMER_READ as usize);
    assert_eq!(
        model.ops[model.ops.len() - 3..],
        [Op::Wake(WakeBy::Nothing), Op::AckOutcome, Op::AckRtc]
    );
}

#[test]
fn a_bound_beyond_the_counter_writes_nothing() {
    let mut model = Model::new(0, Answer::Never);
    let beyond = 1 << COUNTER_BITS;
    assert_eq!(
        sleep_until(&mut model, request(1_000, beyond)),
        Err(SleepError::BeyondCounter)
    );
    assert_eq!(
        check_timer(&mut model, ticks(1_000), ticks(beyond)),
        Err(SleepError::BeyondCounter)
    );
    assert!(model.ops.is_empty());
}

/// Near its end the counter holds no target that leaves room for the minimum sleep.
#[test]
fn a_minimum_sleep_that_ends_beyond_the_counter_is_too_soon() {
    let last = (1 << COUNTER_BITS) - 1;
    let mut model = Model::new(last - 6, Answer::Never);
    assert_eq!(
        sleep_until(&mut model, request(last - 1, last)),
        Err(SleepError::TooSoon {
            now: ticks(last - 5),
            wake_at: ticks(last - 1),
        })
    );
    assert_eq!(model.ops, [Op::Capture]);
}

fn ticks(count: u64) -> Count {
    Count::new(count)
}

#[test]
fn a_timer_check_arms_the_target_and_reports_the_count_it_fired_at() {
    // Each timer read advances the counter by one: the target at 5 fires
    // after a few reads.
    let mut model = Model::new(0, Answer::Never);
    let fired = check_timer(&mut model, ticks(5), ticks(100)).unwrap();
    assert!(fired.count() >= 5);
    assert_eq!(model.ops[1..3], [Op::AckRtc, Op::Arm(5)]);
    assert_eq!(model.ops.last(), Some(&Op::AckRtc));
    assert!(!model.ops.contains(&Op::Request), "a check never sleeps");
}

#[test]
fn a_timer_that_never_fires_is_no_outcome() {
    let mut model = Model::new(0, Answer::Never);
    model.dead_timer = true;
    assert_eq!(
        check_timer(&mut model, ticks(3), ticks(4)),
        Err(SleepError::NoOutcome { now: ticks(5) })
    );
    assert_eq!(model.ops.last(), Some(&Op::AckRtc));
}

#[test]
fn a_timer_check_refuses_a_past_target_and_a_bound_before_it() {
    let mut model = Model::new(10, Answer::Never);
    assert_eq!(
        check_timer(&mut model, ticks(5), ticks(100)),
        Err(SleepError::TooSoon {
            now: ticks(11),
            wake_at: ticks(5)
        })
    );
    assert_eq!(
        check_timer(&mut model, ticks(50), ticks(50)),
        Err(SleepError::Bound)
    );
}
