use crate::wait::Boot;
use core::cell::Cell;
use oer_protocols_host_link_line::text;

use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::Duration;

use super::Ticking;
use crate::wait::{BootBudget, BootDeadline, BootWait, TICK, WaitFailure};

const WAIT: BootWait = const {
    match BootWait::new("test-wait", Duration::from_micros(50)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

fn budget(micros: u64) -> BootBudget {
    BootBudget::below(Duration::from_micros(micros), Duration::from_secs(9))
        .expect("the budget is below the watchdog")
}

#[test]
fn a_budget_lies_strictly_below_the_armed_watchdog() {
    let watchdog = Duration::from_secs(9);
    assert!(BootBudget::below(Duration::from_secs(9), watchdog).is_none());
    assert!(BootBudget::below(Duration::from_micros(0), watchdog).is_none());
    let budget = BootBudget::below(Duration::from_secs(2), watchdog).expect("below");
    assert!(budget.admits(WAIT));
    assert!(!budget.admits(BootWait::new("long", Duration::from_secs(3)).expect("nonzero")));
}

#[test]
fn a_wait_without_a_bound_is_refused() {
    let failure = BootWait::new("zero", Duration::from_micros(0)).expect_err("zero bound");
    assert_eq!(failure, WaitFailure::ZeroBound("zero"));
    let failure = crate::BootFailure::from(failure);
    assert_eq!(failure.reason(), text!("boot-wait-zero-bound"));
    assert_eq!(failure.wait(), Some("zero"));
}

#[test]
fn a_ready_wait_returns_at_its_first_attempt() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    let attempts = Cell::new(0);
    let value = deadline.poll(WAIT, || {
        attempts.set(attempts.get() + 1);
        Some(7)
    });
    assert_eq!(value, Ok(7));
    assert_eq!(attempts.get(), 1);
}

#[test]
fn a_carried_state_is_each_next_attempt_s_own_until_one_advances_it() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    // Each refusal gives back the state it was handed, one more: the next
    // attempt takes exactly that.
    let mut seen = std::vec::Vec::new();
    let value = deadline.carry(WAIT, 0_u32, |state| {
        seen.push(state);
        if state == 3 {
            Ok("advanced")
        } else {
            Err(state + 1)
        }
    });
    assert_eq!(value, Ok("advanced"));
    assert_eq!(seen, [0, 1, 2, 3]);
}

#[test]
fn a_carried_state_never_advanced_fails_as_a_poll_does() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    let start = virtual_clock.now();
    let value = deadline.carry(WAIT, (), Err::<(), ()>);
    assert_eq!(value, Err(WaitFailure::TimedOut("test-wait")));
    let waited = virtual_clock.now().saturating_duration_since(start);
    assert!(waited >= WAIT.bound(), "{waited:?}");
    assert!(waited < Duration::from_micros(60), "{waited:?}");
    let short = BootDeadline::<_, Boot>::start(&clock, budget(20));
    assert_eq!(
        short.carry(WAIT, (), Err::<(), ()>),
        Err(WaitFailure::DeadlineExceeded("test-wait"))
    );
}

#[test]
fn a_state_that_never_advances_comes_back_as_it_was_last_refused() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    for (whole, failure) in [
        (1_000, WaitFailure::TimedOut("test-wait")),
        (20, WaitFailure::DeadlineExceeded("test-wait")),
    ] {
        let deadline = BootDeadline::<_, Boot>::start(&clock, budget(whole));
        let mut attempts = 0_u32;
        let refused = deadline.carry_or_return(WAIT, 0_u32, |state| {
            attempts += 1;
            Err::<(), _>(state + 1)
        });
        assert_eq!(refused, Err((failure, attempts)));
    }
}

#[test]
fn a_wait_past_its_bound_fails_with_its_name() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    let start = virtual_clock.now();
    let value = deadline.poll(WAIT, || None::<()>);
    assert_eq!(value, Err(WaitFailure::TimedOut("test-wait")));
    let waited = virtual_clock.now().saturating_duration_since(start);
    assert!(waited >= WAIT.bound(), "{waited:?}");
    // The wait ends within a few reads of its bound, not at the deadline.
    assert!(waited < Duration::from_micros(60), "{waited:?}");
}

#[test]
fn hardware_that_completes_at_the_bound_is_seen_by_the_last_attempt() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    let ready_at = virtual_clock
        .now()
        .saturating_add(WAIT.bound())
        .saturating_add(Duration::from_micros(1));
    let value = deadline.poll(WAIT, || (virtual_clock.now() >= ready_at).then_some(()));
    assert_eq!(value, Ok(()));
}

#[test]
fn the_boot_deadline_ends_a_wait_before_its_own_bound() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(20));
    let value = deadline.poll(WAIT, || None::<()>);
    assert_eq!(value, Err(WaitFailure::DeadlineExceeded("test-wait")));
    assert_eq!(deadline.remaining(), Duration::from_micros(0));
}

#[test]
fn a_hold_lasts_its_bound() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    let start = virtual_clock.now();
    assert_eq!(deadline.hold(WAIT), Ok(()));
    let held = virtual_clock.now().saturating_duration_since(start);
    assert!(
        held >= WAIT.bound() && held < Duration::from_micros(55),
        "{held:?}"
    );
}

#[test]
fn a_hold_past_the_deadline_fails_without_waiting() {
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(10));
    let start = virtual_clock.now();
    assert_eq!(
        deadline.hold(WAIT),
        Err(WaitFailure::DeadlineExceeded("test-wait"))
    );
    assert!(virtual_clock.now().saturating_duration_since(start) < Duration::from_micros(5));
}

#[test]
fn a_failure_names_its_reason_and_wait() {
    let failure = crate::BootFailure::from(WaitFailure::TimedOut("cpll-calibration"));
    assert_eq!(failure.reason(), text!("boot-wait-timeout"));
    assert_eq!(failure.wait(), Some("cpll-calibration"));
    let deadline = crate::BootFailure::from(WaitFailure::DeadlineExceeded("x"));
    assert_eq!(deadline.reason(), text!("boot-deadline"));
}

#[test]
fn a_hold_that_overflows_time_is_refused_without_shortening_it() {
    let clock: VirtualClock =
        VirtualClock::starting_at(oer_portable_time_values::Instant::from_micros(u64::MAX));
    let boot = clock.lent();
    let deadline = BootDeadline::<_, Boot>::start(&boot, budget(1_000));
    assert_eq!(
        deadline.hold(WAIT),
        Err(WaitFailure::DeadlineExceeded("test-wait"))
    );
    assert_eq!(clock.now().as_micros(), u64::MAX);
}

#[test]
fn an_exhausted_time_domain_still_runs_the_final_poll_attempt() {
    let clock: VirtualClock =
        VirtualClock::starting_at(oer_portable_time_values::Instant::from_micros(u64::MAX));
    let boot = clock.lent();
    let deadline = BootDeadline::<_, Boot>::start(&boot, budget(1_000));
    assert_eq!(deadline.poll(WAIT, || Some(7)), Ok(7));
    assert_eq!(
        deadline.poll(WAIT, || None::<()>),
        Err(WaitFailure::DeadlineExceeded("test-wait"))
    );
}

#[test]
fn a_device_s_wait_counts_its_bound_from_its_own_start() {
    use oer_portable_time_contracts_settle::Wait;
    // The device's wait of the boot: each use one poll of the bounded wait,
    // its bound counted from its own start, so a second use is not spent by
    // the first's time.
    const SHORT: BootWait = match BootWait::new("short", Duration::from_micros(2)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    };
    let virtual_clock = VirtualClock::new();
    let clock = Ticking::new(&virtual_clock);
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    let wait = deadline.bounded(SHORT);
    // The start is idle only at the attempt that sees the bound.
    let mut starts = 0;
    assert_eq!(
        wait.until_idle(|| {
            starts += 1;
            starts == 2
        }),
        Ok(())
    );
    // The completion's wait begins with its own bound: its first sample
    // runs and ends it.
    let samples = Cell::new(0);
    assert_eq!(
        wait.until_idle(|| {
            samples.set(samples.get() + 1);
            true
        }),
        Ok(())
    );
    assert_eq!(samples.get(), 1);
    // Never idle: the wait's bound ends it with its name.
    assert_eq!(
        wait.until_idle(|| false),
        Err(WaitFailure::TimedOut("short"))
    );
}

/// A settle begun at the very end of a tick has its whole bound yet.
#[test]
fn a_hold_begun_at_a_tick_s_end_lasts_its_whole_bound() {
    let clock = Fine {
        nanos: Cell::new(899),
        step_nanos: Cell::new(0),
    };
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    clock.step_nanos.set(100);
    let started = clock.nanos.get() + 100;
    assert_eq!(deadline.hold(WAIT), Ok(()));
    let held = clock.nanos.get() - started;
    let bound = WAIT.bound().as_micros() * 1_000;
    assert!((bound..=bound + 1_100).contains(&held), "{held} ns");
}

/// Time kept in nanoseconds and shown in whole microseconds, moved
/// `step_nanos` at every read: a clock whose tick turns between reads.
struct Fine {
    nanos: Cell<u64>,
    step_nanos: Cell<u64>,
}

impl Clock<crate::wait::Boot> for Fine {
    fn now(&self) -> crate::wait::BootInstant {
        let nanos = self.nanos.get() + self.step_nanos.get();
        self.nanos.set(nanos);
        crate::wait::BootInstant::from_micros(nanos / 1_000)
    }
}

#[test]
fn a_one_tick_wait_begun_at_a_tick_s_end_gives_its_hardware_the_whole_tick() {
    const ONE_TICK: BootWait = match BootWait::new("one-tick", crate::wait::TICK) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    };
    // The wait starts 1 ns before the first tick's turn; the hardware ends
    // one whole tick after that; each read moves the time 100 ns.
    let clock = Fine {
        nanos: Cell::new(899),
        step_nanos: Cell::new(0),
    };
    let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
    clock.step_nanos.set(100);
    // The wait's first read, which starts it, sees 999 ns.
    let started = clock.nanos.get() + 100;
    let value = deadline.poll(ONE_TICK, || {
        (clock.nanos.get() >= started + 1_000).then_some(())
    });
    assert_eq!(value, Ok(()), "ended at {} ns", clock.nanos.get());
    // A wait that never ends still ends, within two ticks of its start.
    let started = clock.nanos.get();
    let never = deadline.poll(ONE_TICK, || None::<()>);
    assert_eq!(never, Err(WaitFailure::TimedOut("one-tick")));
    assert!(
        clock.nanos.get() - started <= 2_100,
        "{} ns",
        clock.nanos.get() - started
    );
}

/// Over a journal each hold is one entry, of its bound and the tick that is added to it, the
/// shortest one too; one that the deadline refuses has not begun and leaves none.
#[test]
fn a_hold_stands_in_a_journal_and_a_refused_one_does_not() {
    use oer_portable_machine_model::{AsWritten, Entry, JournalLog, RunDuration};

    for micros in [1, 50] {
        let wait = BootWait::new("held", Duration::from_micros(micros)).expect("nonzero");
        for (budget_micros, held) in [(1_000, true), (micros, false)] {
            let log = JournalLog::<_, ()>::marked(AsWritten);
            let clock = log.read_time();
            let deadline = BootDeadline::<_, Boot>::start(&clock, budget(budget_micros));
            log.mark(());
            assert_eq!(
                deadline.hold(wait).is_ok(),
                held,
                "{micros} {budget_micros}"
            );
            log.mark(());
            // One look at the deadline is no wait.
            let _looked = deadline.check("a stretch");
            let spun = Entry::Spun(RunDuration::from_micros(micros + TICK.as_micros()));
            let marked = [Entry::Mark(()), Entry::Mark(())];
            let expected = if held {
                std::vec![marked[0], spun, marked[1]]
            } else {
                marked.to_vec()
            };
            assert_eq!(log.entries(), expected, "{micros} {budget_micros}");
        }
    }
}

/// A poll looks at the clock once between two of its tries, so it stands by them alone, ready or
/// run out.
#[test]
fn a_poll_whose_tries_stand_in_a_journal_adds_nothing_to_them() {
    use oer_portable_machine_model::{AsWritten, Entry, JournalLog};

    for ready_at in [1, 2, 5, u32::MAX] {
        let log = JournalLog::<_, u32>::marked(AsWritten);
        let clock = log.read_time();
        let deadline = BootDeadline::<_, Boot>::start(&clock, budget(1_000));
        let mut tries = 0;
        let polled = deadline.poll(WAIT, || {
            tries += 1;
            log.mark(tries);
            (tries >= ready_at).then_some(())
        });
        assert_eq!(polled.is_ok(), ready_at != u32::MAX);
        let expected: std::vec::Vec<_> = (1..=tries).map(Entry::Mark).collect();
        assert_eq!(log.entries(), expected);
    }
}
