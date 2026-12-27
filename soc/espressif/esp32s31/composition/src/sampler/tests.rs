use super::*;
use core::cell::{Cell, RefCell};

/// What the fake timer was asked, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    Start(Target),
    To(Target),
    Stop,
    Acknowledge,
}

/// The timer's hardware and the handler's line, as the task and the handler share them.
#[derive(Default)]
struct Bench {
    calls: RefCell<Vec<Call>>,
    open: Cell<bool>,
}

struct Fake<'a>(&'a Bench);

impl Alarm for Fake<'_> {
    fn start(&mut self, target: Target) {
        self.0.calls.borrow_mut().push(Call::Start(target));
    }

    fn move_to(&mut self, target: Target) {
        self.0.calls.borrow_mut().push(Call::To(target));
    }

    fn stop(&mut self) {
        self.0.calls.borrow_mut().push(Call::Stop);
    }

    fn acknowledge(&mut self) {
        self.0.calls.borrow_mut().push(Call::Acknowledge);
    }
}

/// The line, open from its making and closed at its end.
struct Line<'a>(&'a Bench);

impl Way for Line<'_> {
    fn again(&self) {
        self.0.open.set(true);
    }
}

impl Drop for Line<'_> {
    fn drop(&mut self) {
        self.0.open.set(false);
    }
}

const N: usize = BATCH + 2;
type S<'a> = Sampler<'a, Line<'a>, N>;
type H<'a> = Handler<'a, Fake<'a>, N>;

/// A sampler and its handler, whose first entry came: no session waited for it.
fn sampler<'a>(bench: &'a Bench, queues: &'a mut Queues<N>) -> (S<'a>, H<'a>) {
    let (task, mut handler) = queues.split(Fake(bench));
    let way = Line(bench);
    way.again();
    let sampler = task.sampler(way);
    assert_eq!(tick(bench, &mut handler, 0), Tells::Nothing);
    assert!(!bench.open.get());
    bench.calls.borrow_mut().clear();
    (sampler, handler)
}

/// The target so many microseconds behind the counter's start.
const fn behind(micros: u64) -> Target {
    Target::after_start(Duration::from_micros(micros))
}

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

/// The timer's event, which enters by an open line alone, at `pc`: the entry closes the line
/// under what stands.
fn tick(bench: &Bench, handler: &mut H<'_>, pc: u32) -> Tells {
    assert!(bench.open.get(), "nothing enters by a closed line");
    let Entered { leaves, tells } = handler.enter(at(pc));
    if leaves == Leaves::Stands {
        bench.open.set(false);
    }
    tells
}

/// Start a session, which its first entry takes up.
fn start(bench: &Bench, sampler: &mut S<'_>, handler: &mut H<'_>, micros: u64) {
    let Stands::Idle(idle) = sampler.stands() else {
        panic!("no session runs");
    };
    idle.start(period(micros));
    assert_eq!(tick(bench, handler, 0), Tells::Nothing);
}

/// Ask the session that runs to stop.
fn stop(sampler: &mut S<'_>) {
    let Stands::Runs(runs) = sampler.stands() else {
        panic!("a session runs");
    };
    runs.stop();
}

/// The account of a session that ended.
fn ended(sampler: &mut S<'_>) -> Account {
    let Stands::Ended(account) = sampler.stands() else {
        panic!("the session ended");
    };
    account
}

fn samples(sampler: &S<'_>) -> Vec<(u32, u32)> {
    core::iter::from_fn(|| sampler.sample())
        .map(|sample| (sample.tick(), sample.pc()))
        .collect()
}

#[test]
fn every_tick_is_due_a_whole_period_after_the_last_whatever_the_latency() {
    let (bench, mut queues) = (Bench::default(), Queues::new());
    let (mut sampler, mut handler) = sampler(&bench, &mut queues);
    start(&bench, &mut sampler, &mut handler, 1000);
    for pc in 0..3 {
        let _ = tick(&bench, &mut handler, 0x4000_0000 + pc);
    }
    assert_eq!(
        samples(&sampler),
        [(0, 0x4000_0000), (1, 0x4000_0001), (2, 0x4000_0002)]
    );
    // Each event is cleared before the alarm behind it is laid, which may come at once.
    assert_eq!(
        *bench.calls.borrow(),
        [
            Call::Acknowledge,
            Call::Start(behind(1000)),
            Call::Acknowledge,
            Call::To(behind(2000)),
            Call::Acknowledge,
            Call::To(behind(3000)),
            Call::Acknowledge,
            Call::To(behind(4000))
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

/// The event that ends a session stands behind a closed line, for the next start to enter by.
#[test]
fn a_stop_takes_no_sample_and_the_next_session_counts_from_zero() {
    let (bench, mut queues) = (Bench::default(), Queues::new());
    let (mut sampler, mut handler) = sampler(&bench, &mut queues);
    for _ in 0..2 {
        start(&bench, &mut sampler, &mut handler, 500);
        let _ = tick(&bench, &mut handler, 7);
        stop(&mut sampler);
        assert!(matches!(sampler.stands(), Stands::Runs(_)), "until a tick");
        assert_eq!(tick(&bench, &mut handler, 8), Tells::Waits);
        assert!(!bench.open.get());
        assert_eq!(bench.calls.borrow().last(), Some(&Call::Stop));
        assert_eq!(
            ended(&mut sampler),
            Account {
                ticks: 1,
                missed: 0,
                end: End::Stopped
            }
        );
        assert_eq!(samples(&sampler), [(0, 7)]);
    }
}

/// Let go in the midst of a session, or without one: nothing enters any more.
#[test]
fn a_sampler_that_is_let_go_closes_the_line() {
    for runs in [false, true] {
        let (bench, mut queues) = (Bench::default(), Queues::new());
        let (mut sampler, mut handler) = sampler(&bench, &mut queues);
        if runs {
            start(&bench, &mut sampler, &mut handler, 500);
            assert!(bench.open.get());
        }
        drop(sampler);
        assert!(!bench.open.get());
    }
}

#[test]
fn a_sample_that_finds_the_queue_full_is_counted_and_the_schedule_goes_on() {
    let (bench, mut queues) = (Bench::default(), Queues::new());
    let (mut sampler, mut handler) = sampler(&bench, &mut queues);
    start(&bench, &mut sampler, &mut handler, 100);
    let held = u32::try_from(N).unwrap();
    for pc in 0..held + 2 {
        let _ = tick(&bench, &mut handler, pc);
    }
    let kept: Vec<_> = (0..held).map(|at| (at, at)).collect();
    assert_eq!(samples(&sampler), kept);
    let _ = tick(&bench, &mut handler, 6);
    assert_eq!(samples(&sampler), [(held + 2, 6)], "the ticks tell the gap");
    stop(&mut sampler);
    let _ = tick(&bench, &mut handler, 0);
    assert_eq!(
        ended(&mut sampler),
        Account {
            ticks: held + 3,
            missed: 2,
            end: End::Stopped
        }
    );
}

/// A wake is dearer than a tick: one goes for a batch, at its last sample, and one for the end.
#[test]
fn the_task_is_woken_for_a_batch_and_for_the_end_alone() {
    let (bench, mut queues) = (Bench::default(), Queues::new());
    let (mut sampler, mut handler) = sampler(&bench, &mut queues);
    start(&bench, &mut sampler, &mut handler, 100);
    for _ in 0..2 {
        for pc in 1..BATCH {
            assert_eq!(tick(&bench, &mut handler, 1), Tells::Nothing, "{pc}");
            assert!(!sampler.is_due());
        }
        assert_eq!(tick(&bench, &mut handler, 1), Tells::Waits);
        assert!(sampler.is_due());
        assert_eq!(tick(&bench, &mut handler, 1), Tells::Nothing, "it is told");
        assert_eq!(samples(&sampler).len(), BATCH + 1);
    }
    stop(&mut sampler);
    assert!(!sampler.is_due());
    assert_eq!(tick(&bench, &mut handler, 1), Tells::Waits);
    assert!(sampler.is_due());
}

/// The next session's last tick: its ticks but one are behind it.
fn runs_out_next(handler: &mut H<'_>) {
    let Running::Session(session) = &mut handler.running else {
        panic!("a session runs");
    };
    session.ticks = TickNumber::ONES.get();
}

#[test]
fn a_session_that_ran_out_waits_for_its_stop_and_the_next_one_runs() {
    let (bench, mut queues) = (Bench::default(), Queues::new());
    let (mut sampler, mut handler) = sampler(&bench, &mut queues);
    start(&bench, &mut sampler, &mut handler, 1000);
    runs_out_next(&mut handler);
    assert_eq!(tick(&bench, &mut handler, 1), Tells::Nothing);
    assert_eq!(tick(&bench, &mut handler, 2), Tells::Waits);
    assert!(!bench.open.get());
    assert_eq!(samples(&sampler), [(TickNumber::ONES.get(), 1)]);
    let Account { ticks, end, .. } = ended(&mut sampler);
    assert_eq!((ticks, end), (1 << TICK_BITS, End::RanOut));
}

/// A command may end before its session's first tick: the stop asked by then is
/// this session's, and the first tick ends it without a sample.
#[test]
fn a_stop_before_the_first_tick_ends_the_session() {
    let (bench, mut queues) = (Bench::default(), Queues::new());
    let (mut sampler, mut handler) = sampler(&bench, &mut queues);
    start(&bench, &mut sampler, &mut handler, 1000);
    stop(&mut sampler);
    let _ = tick(&bench, &mut handler, 1);
    let Account { ticks, end, .. } = ended(&mut sampler);
    assert_eq!((ticks, end), (0, End::Stopped));
    assert_eq!(samples(&sampler), []);
    // The next session runs.
    start(&bench, &mut sampler, &mut handler, 1000);
    let _ = tick(&bench, &mut handler, 5);
    assert_eq!(samples(&sampler), [(0, 5)]);
}

/// The stop of a session that ran out as it was asked waits, and beside it the next session's,
/// asked before its first tick: each is its own session's.
#[test]
fn two_sessions_stops_wait_at_once_and_each_names_its_own() {
    let (bench, mut queues) = (Bench::default(), Queues::new());
    let (mut sampler, mut handler) = sampler(&bench, &mut queues);
    start(&bench, &mut sampler, &mut handler, 1000);
    runs_out_next(&mut handler);
    let _ = tick(&bench, &mut handler, 1);
    // It is out of ticks; the stop comes between the end and the task's look at it.
    let Stands::Runs(runs) = sampler.stands() else {
        panic!("it runs");
    };
    let entered = handler.enter(at(2));
    assert_eq!(entered.leaves, Leaves::Stands);
    // Asked twice, it sends one: the next session's has its place.
    runs.stop();
    assert_eq!(ended(&mut sampler).end, End::RanOut);
    start(&bench, &mut sampler, &mut handler, 1000);
    stop(&mut sampler);
    stop(&mut sampler);
    let _ = tick(&bench, &mut handler, 2);
    let Account { ticks, end, .. } = ended(&mut sampler);
    assert_eq!((ticks, end), (0, End::Stopped));
    // Neither stops the session after them.
    start(&bench, &mut sampler, &mut handler, 1000);
    let _ = tick(&bench, &mut handler, 3);
    assert_eq!(samples(&sampler), [(0, 3)]);
}

#[test]
fn a_period_lies_within_its_bounds() {
    for (micros, taken) in [(49, false), (50, true), (100_000, true), (100_001, false)] {
        assert_eq!(Period::new(Duration::from_micros(micros)).is_ok(), taken);
    }
}
