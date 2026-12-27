use super::*;
use core::cell::RefCell;

/// What the fake timer was asked, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    Start(u64),
    At(u64),
    Disarm,
}

/// A timer that takes no target from `ends` on.
struct Fake<'a> {
    calls: &'a RefCell<Vec<Call>>,
    ends: u64,
}

impl Fake<'_> {
    fn target(&self, call: Call, target: Duration) -> Result<(), TargetRefused> {
        self.calls.borrow_mut().push(call);
        if target.as_micros() < self.ends {
            Ok(())
        } else {
            Err(TargetRefused)
        }
    }
}

impl Alarm for Fake<'_> {
    fn start(&mut self, target: Duration) -> Result<(), TargetRefused> {
        self.target(Call::Start(target.as_micros()), target)
    }

    fn alarm_at(&mut self, target: Duration) -> Result<(), TargetRefused> {
        self.target(Call::At(target.as_micros()), target)
    }

    fn disarm(&mut self) {
        self.calls.borrow_mut().push(Call::Disarm);
    }

    fn masked<R>(body: impl FnOnce() -> R) -> R {
        body()
    }
}

const N: usize = BATCH + 2;
type Q<'a> = Queues<Fake<'a>, N>;

fn period(micros: u64) -> Period {
    Period::new(Duration::from_micros(micros)).unwrap()
}

fn at(pc: u32) -> Interrupted {
    Interrupted {
        pc,
        caller: None,
        level: HartLevel::of_byte(3),
        beside: None,
    }
}

/// A tick at `pc`, whatever the task is told of it.
fn tick(handler: &mut Handler<'_, Fake<'_>, N>, pc: u32) {
    match handler.tick(at(pc)) {
        Tells::Nothing | Tells::Waits => {}
    }
}

/// A session on `idle`, which the timer takes.
fn start<'a>(sampler: &mut Sampler<'_, Fake<'a>, N>, idle: Idle<Fake<'a>>, micros: u64) -> Runs {
    let Ok(runs) = sampler.start(idle, period(micros)) else {
        panic!("the timer takes the period");
    };
    runs
}

/// The account of a session that ended, and the right to start the next.
fn ended<'a>(sampler: &mut Sampler<'_, Fake<'a>, N>, runs: Runs) -> (Account, Idle<Fake<'a>>) {
    let Ok(ended) = sampler.ended(runs) else {
        panic!("the session ended");
    };
    ended
}

/// Asks a session that runs to stop, whose next tick is `tick`: its account
/// and the right to start the next.
fn stop<'a>(
    sampler: &mut Sampler<'_, Fake<'a>, N>,
    runs: Runs,
    tick: impl FnOnce(),
) -> (Account, Idle<Fake<'a>>) {
    let runs = sampler.stop(runs);
    let Err(runs) = sampler.ended(runs) else {
        panic!("it runs until a tick finds the stop");
    };
    tick();
    ended(sampler, runs)
}

fn samples(sampler: &Sampler<'_, Fake<'_>, N>) -> Vec<(u32, u32)> {
    core::iter::from_fn(|| sampler.sample())
        .map(|sample| (sample.tick(), sample.pc()))
        .collect()
}

#[test]
fn every_tick_is_due_a_whole_period_after_the_last_whatever_the_latency() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: u64::MAX,
    });
    let _runs = start(&mut sampler, idle, 1000);
    for pc in 0..3 {
        tick(&mut handler, 0x4000_0000 + pc);
    }
    assert_eq!(
        samples(&sampler),
        [(0, 0x4000_0000), (1, 0x4000_0001), (2, 0x4000_0002)]
    );
    assert_eq!(
        *calls.borrow(),
        [
            Call::Start(1000),
            Call::At(2000),
            Call::At(3000),
            Call::At(4000)
        ]
    );
}

#[test]
fn a_sample_keeps_its_address_its_caller_and_its_level() {
    let known = Sample::new(
        TickNumber::ONES,
        Interrupted {
            pc: u32::MAX,
            caller: Some(0x4000_2004),
            level: HartLevel::of_byte(0xf7),
            beside: Some(0x4000_3000),
        },
    );
    assert_eq!(
        (
            known.tick(),
            known.pc(),
            known.caller(),
            known.level(),
            known.beside()
        ),
        (
            0x00ff_ffff,
            u32::MAX,
            Some(0x4000_2004),
            HartLevel::of_byte(0xf7),
            Some(0x4000_3000)
        )
    );
    let alone = Sample::new(TickNumber::ONES, at(1));
    assert_eq!((alone.caller(), alone.beside()), (None, None));
    assert_eq!(size_of::<Sample>(), 16);
}

#[test]
fn a_stop_takes_no_sample_and_the_next_session_counts_from_zero() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, mut idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: u64::MAX,
    });
    for _ in 0..2 {
        let runs = start(&mut sampler, idle, 500);
        tick(&mut handler, 7);
        let (account, next) = stop(&mut sampler, runs, || tick(&mut handler, 8));
        idle = next;
        assert_eq!(
            account,
            Account {
                ticks: 1,
                missed: 0,
                end: End::Stopped
            }
        );
        assert_eq!(calls.borrow().last(), Some(&Call::Disarm));
        assert_eq!(samples(&sampler), [(0, 7)]);
    }
}

#[test]
fn a_sample_that_finds_the_queue_full_is_counted_and_the_schedule_goes_on() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: u64::MAX,
    });
    let runs = start(&mut sampler, idle, 100);
    let held = u32::try_from(N).unwrap();
    for pc in 0..held + 2 {
        tick(&mut handler, pc);
    }
    let kept: Vec<_> = (0..held).map(|at| (at, at)).collect();
    assert_eq!(samples(&sampler), kept);
    tick(&mut handler, 6);
    assert_eq!(samples(&sampler), [(held + 2, 6)], "the ticks tell the gap");
    let (account, _) = stop(&mut sampler, runs, || tick(&mut handler, 0));
    assert_eq!(
        account,
        Account {
            ticks: held + 3,
            missed: 2,
            end: End::Stopped
        }
    );
}

/// A wake is dearer than a tick: one goes for a batch, at its last sample, and one for the end. A
/// tick without a session wakes nobody.
#[test]
fn the_task_is_woken_for_a_batch_and_for_the_end_alone() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: u64::MAX,
    });
    assert_eq!(handler.tick(at(0)), Tells::Nothing);
    let runs = start(&mut sampler, idle, 100);
    for _ in 0..2 {
        for pc in 1..BATCH {
            assert_eq!(handler.tick(at(1)), Tells::Nothing, "{pc}");
            assert!(!sampler.is_due());
        }
        assert_eq!(handler.tick(at(1)), Tells::Waits);
        assert!(sampler.is_due());
        assert_eq!(handler.tick(at(1)), Tells::Nothing, "it is told already");
        assert_eq!(samples(&sampler).len(), BATCH + 1);
    }
    let runs = sampler.stop(runs);
    assert!(!sampler.is_due());
    assert_eq!(handler.tick(at(1)), Tells::Waits);
    assert!(sampler.is_due());
    let _idle = ended(&mut sampler, runs);
    assert_eq!(handler.tick(at(1)), Tells::Nothing);
}

#[test]
fn a_session_that_ran_out_waits_for_its_stop_and_the_next_one_runs() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: 3000,
    });
    let runs = start(&mut sampler, idle, 1000);
    tick(&mut handler, 1);
    tick(&mut handler, 2);
    assert_eq!(calls.borrow().last(), Some(&Call::Disarm));
    let runs = sampler.stop(runs);
    let (account, idle) = ended(&mut sampler, runs);
    assert_eq!(
        account,
        Account {
            ticks: 2,
            missed: 0,
            end: End::RanOut,
        }
    );
    // The stop it did not need is not the next session's.
    let _runs = start(&mut sampler, idle, 1000);
    tick(&mut handler, 5);
    assert_eq!(samples(&sampler), [(0, 5)]);
}

/// A command may end before its session's first tick: the stop asked by then is
/// this session's, and the first tick ends it without a sample.
#[test]
fn a_stop_before_the_first_tick_ends_the_session() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: u64::MAX,
    });
    let runs = start(&mut sampler, idle, 1000);
    let (account, idle) = stop(&mut sampler, runs, || tick(&mut handler, 1));
    assert_eq!(
        account,
        Account {
            ticks: 0,
            missed: 0,
            end: End::Stopped
        }
    );
    assert_eq!(samples(&sampler), []);
    // The next session runs.
    let _runs = start(&mut sampler, idle, 1000);
    tick(&mut handler, 5);
    assert_eq!(samples(&sampler), [(0, 5)]);
}

/// The stop of a session that ran out waits, and beside it the next session's,
/// asked before its first tick: each is its own session's.
#[test]
fn two_sessions_stops_wait_at_once_and_each_names_its_own() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: 2000,
    });
    let runs = start(&mut sampler, idle, 1000);
    tick(&mut handler, 1);
    // Asked twice, it sends one: the next session's has its place.
    let runs = sampler.stop(runs);
    let runs = sampler.stop(runs);
    let (account, idle) = ended(&mut sampler, runs);
    assert_eq!((account.ticks, account.end), (1, End::RanOut));
    let runs = start(&mut sampler, idle, 1000);
    let (account, _) = stop(&mut sampler, runs, || tick(&mut handler, 2));
    assert_eq!((account.ticks, account.end), (0, End::Stopped));
}

#[test]
fn a_refused_first_target_leaves_the_sampler_idle() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: 700,
    });
    let Err(idle) = sampler.start(idle, period(1000)) else {
        panic!("the timer takes no such target");
    };
    assert_eq!(calls.borrow().last(), Some(&Call::Disarm));
    tick(&mut handler, 1);
    assert_eq!(samples(&sampler), []);
    let _runs = start(&mut sampler, idle, 500);
}

#[test]
fn a_period_lies_within_its_bounds() {
    for (micros, taken) in [(49, false), (50, true), (100_000, true), (100_001, false)] {
        assert_eq!(Period::new(Duration::from_micros(micros)).is_ok(), taken);
    }
}
