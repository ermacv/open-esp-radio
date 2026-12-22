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

const N: usize = 4;
type Q<'a> = Queues<Fake<'a>, N>;

fn period(micros: u64) -> Period {
    Period::new(Duration::from_micros(micros)).unwrap()
}

fn at(pc: u32) -> Interrupted {
    Interrupted {
        pc,
        caller: None,
        level: 3,
    }
}

/// Asks a session that runs to stop, whose next tick is `tick`: its account
/// and the right to start the next.
fn stop<'a>(
    sampler: &mut Sampler<'_, Fake<'a>, N>,
    tick: impl FnOnce(),
) -> (Account, Idle<Fake<'a>>) {
    sampler.stop();
    assert!(
        sampler.ended().is_none(),
        "it runs until a tick finds the stop"
    );
    tick();
    sampler.ended().expect("the tick ends it")
}

fn samples(sampler: &mut Sampler<'_, Fake<'_>, N>) -> Vec<(u32, u32)> {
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
    assert!(sampler.start(idle, period(1000)).is_ok());
    for pc in 0..3 {
        handler.tick(at(0x4000_0000 + pc));
    }
    assert_eq!(
        samples(&mut sampler),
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
            level: 0xf7,
        },
    );
    assert_eq!(
        (known.tick(), known.pc(), known.caller(), known.level()),
        (0x00ff_ffff, u32::MAX, Some(0x4000_2004), 0xf7)
    );
    assert_eq!(Sample::new(TickNumber::ONES, at(1)).caller(), None);
    assert_eq!(size_of::<Sample>(), 12);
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
        assert!(sampler.start(idle, period(500)).is_ok());
        handler.tick(at(7));
        let (account, next) = stop(&mut sampler, || handler.tick(at(8)));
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
        assert_eq!(samples(&mut sampler), [(0, 7)]);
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
    assert!(sampler.start(idle, period(100)).is_ok());
    for pc in 0..6 {
        handler.tick(at(pc));
    }
    assert_eq!(samples(&mut sampler), [(0, 0), (1, 1), (2, 2), (3, 3)]);
    handler.tick(at(6));
    assert_eq!(samples(&mut sampler), [(6, 6)], "the ticks tell the gap");
    let (account, _) = stop(&mut sampler, || handler.tick(at(0)));
    assert_eq!(
        account,
        Account {
            ticks: 7,
            missed: 2,
            end: End::Stopped
        }
    );
}

#[test]
fn a_session_that_ran_out_waits_for_its_stop_and_the_next_one_runs() {
    let calls = RefCell::new(Vec::new());
    let mut queues = Q::new();
    let (mut sampler, idle, mut handler) = queues.split(Fake {
        calls: &calls,
        ends: 3000,
    });
    assert!(sampler.start(idle, period(1000)).is_ok());
    handler.tick(at(1));
    handler.tick(at(2));
    assert_eq!(calls.borrow().last(), Some(&Call::Disarm));
    sampler.stop();
    let (account, idle) = sampler.ended().expect("it ran out");
    assert_eq!(
        account,
        Account {
            ticks: 2,
            missed: 0,
            end: End::RanOut,
        }
    );
    assert!(sampler.ended().is_none(), "an account is told once");
    // The stop it did not need is not the next session's.
    assert!(sampler.start(idle, period(1000)).is_ok());
    handler.tick(at(5));
    assert_eq!(samples(&mut sampler), [(0, 5)]);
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
    handler.tick(at(1));
    assert_eq!(samples(&mut sampler), []);
    assert!(sampler.start(idle, period(500)).is_ok());
}

#[test]
fn a_period_lies_within_its_bounds() {
    for (micros, taken) in [(49, false), (50, true), (100_000, true), (100_001, false)] {
        assert_eq!(Period::new(Duration::from_micros(micros)).is_ok(), taken);
    }
}
