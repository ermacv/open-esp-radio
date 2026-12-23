//! The switchable diagnostics over the service's publishing: off they ask
//! once a turn and count nothing, read no clock; on they count walks, ends
//! told and frames built at the points that do that work, and the same
//! script decides the same either way.

use super::super::probe::Probe;
use super::*;
use crate::{Counters, Counting, Diagnosis, Reading, ReadingClock, STAGES, Stage, Ticks};

/// What a script decided: every frame the port took, every result, and every
/// step the sink heard, turns marked.
type Decided = (Vec<Vec<u8>>, Vec<Sent>, Vec<Step>);

/// The refusal in the middle of a turn, then everything sent: the steps a
/// turn's publishing meets most (frames, a refusal, frames after it).
fn refusal_script<'n, Net: Brand + 'n>(right: NetworkClaim<Net>, diagnostics: Probe) -> Decided {
    let PlanBench {
        service,
        mut sockets,
        wire,
        policy,
        stop,
        clock,
    } = plan_bench_diagnosed::<_, _>(right, diagnostics);
    let mut events = TurnMarks(policy.clone());
    let drive = async {
        let observers = queue_four_each(&mut sockets, &wire).await;
        take_then_fill(&wire, 5);
        settle().await;
        open_port(&wire, Room::Free);
        let mut results = Vec::new();
        for observer in observers {
            results.push(result_of(observer).await);
        }
        stop.try_send(()).ok().unwrap();
        results
    };
    let serve = async {
        let mut service = service;
        let _cause = service.run(clock, &mut events).await;
        service.retire()
    };
    let (mut ended, results) = run_tasks(clock, serve, drive);
    home(&mut ended, &mut sockets);
    let sent = wire.0.borrow().sent.clone();
    let steps = policy.0.borrow().clone();
    (sent, results, steps)
}

#[test]
fn off_diagnostics_count_nothing_and_read_no_clock() {
    with_local_network(|right| {
        let probe = Probe::default();
        let _decided = refusal_script(right, probe.clone());
        let probed = probe.0.borrow();
        assert!(probed.asked > 0, "each turn asks");
        assert_eq!(probed.clock, 0, "no clock read");
        assert_eq!(probed.adds, 0, "no count handed over");
        assert_eq!(probed.total, Diagnosis::default());
    });
}

#[test]
fn the_same_script_decides_the_same_with_diagnostics_on_and_off() {
    let off = with_local_network(|right| refusal_script(right, Probe::default()));
    let probe = Probe::on();
    let on = with_local_network(|right| refusal_script(right, probe.clone()));
    assert_eq!(on.0, off.0, "the same frames, in the same order");
    assert_eq!(on.1, off.1, "the same results");
    assert_eq!(on.2, off.2, "the same frames and publishing ends");
    assert_ne!(probe.total(), Diagnosis::default(), "and on, it counted");
}

#[test]
fn publishing_counts_its_walks_ends_and_frames() {
    with_local_network(|right| {
        let probe = Probe::on();
        let (sent, results, steps) = refusal_script(right, probe.clone());
        let total = probe.total();
        let count = |wanted: fn(&Step) -> bool| {
            u32::try_from(steps.iter().filter(|s| wanted(s)).count()).unwrap()
        };
        assert_eq!(total.turns, count(|step| *step == Step::Turn));
        // The port refuses for room before any fill, so every frame it was
        // asked to fill is one it took.
        assert_eq!(total.materialised, u32::try_from(sent.len()).unwrap());
        // Each datagram's end is told once, by its socket's ended chain.
        assert_eq!(results.len(), 8);
        assert_eq!(total.told, 9, "the first datagram and the eight after it");
        // Each sent datagram was visited by the walk that chose it; a walk is
        // one a frame or a publishing's end, and none visits more than every
        // place of both sockets.
        assert!(total.walked >= 9, "{total:?}");
        let walks = count(|step| *step == Step::Accepted)
            + count(|step| matches!(step, Step::Published(_)));
        assert!(
            total.walked <= walks * u32::try_from(2 * PLAN_CREDITS).unwrap(),
            "{total:?}"
        );
    });
}

#[test]
fn each_turn_s_stages_take_the_clock_between_their_ends() {
    with_local_network(|right| {
        let probe = Probe::on();
        let _decided = refusal_script(right, probe.clone());
        let probed = probe.0.borrow();
        let total = probed.total;
        let turns = u64::from(total.turns);
        // The probe's clock moves one tick a read: a turn reads it at its start
        // and at each of its six stages' ends.
        for stage in [
            Stage::Intake,
            Stage::Returns,
            Stage::Receive,
            Stage::Notices,
            Stage::Publish,
            Stage::Settle,
        ] {
            assert_eq!(total.ticks(stage), Ticks::new(turns), "{stage:?}");
        }
        assert_eq!(
            total.ticks(Stage::Waiting),
            Ticks::new(0),
            "no returns came to a wait"
        );
        assert_eq!(probed.clock, 7 * turns);
        assert_eq!(
            total
                .stage_ticks
                .iter()
                .map(|ticks| ticks.count())
                .sum::<u64>(),
            6 * turns,
            "{STAGES} stages"
        );
    });
}

#[test]
fn diagnostics_switched_on_count_from_the_next_turn() {
    with_local_network(|right| {
        let probe = Probe::default();
        let PlanBench {
            service,
            mut sockets,
            wire,
            policy,
            stop,
            clock,
        } = plan_bench_diagnosed(right, probe.clone());
        let mut events = TurnMarks(policy.clone());
        let switched = core::cell::Cell::new(0);
        let drive = async {
            let observers = queue_four_each(&mut sockets, &wire).await;
            switched.set(policy.0.borrow().len());
            probe.switch(crate::tests::probe::ProbeSwitch::On);
            open_port(&wire, Room::Free);
            for observer in observers {
                assert_eq!(result_of(observer).await, Sent::Ended(Outcome::Accepted));
            }
            settle().await;
            probe.switch(crate::tests::probe::ProbeSwitch::Off);
            let off = policy.0.borrow().len();
            // Off again: the next turns count nothing.
            let _late = plan_send(&mut sockets[0], b"late").await;
            settle().await;
            stop.try_send(()).ok().unwrap();
            off
        };
        let serve = async {
            let mut service = service;
            let _cause = service.run(clock, &mut events).await;
            service.retire()
        };
        let (_ended, off) = run_tasks(clock, serve, drive);
        let steps = policy.0.borrow();
        let on_turns = steps[switched.get()..off]
            .iter()
            .filter(|step| **step == Step::Turn)
            .count();
        let total = probe.total();
        assert!(on_turns > 0);
        assert_eq!(total.turns, u32::try_from(on_turns).unwrap());
        assert_eq!(
            total.told, 8,
            "the eight ends told while on, not the first's"
        );
    });
}

/// A clock that counts its readings.
struct Reads<'a>(&'a core::cell::Cell<u64>);

impl ReadingClock for Reads<'_> {
    fn reading(&mut self) -> Reading {
        self.0.set(self.0.get() + 1);
        Reading::new(self.0.get())
    }
}

/// The reader's own work through [`Counters`]: nothing before it says on,
/// each count in one taking and no other, whole turns in each, and nothing
/// after it says off.
#[test]
fn a_reader_on_the_executor_takes_each_count_once() {
    with_local_network(|right| {
        let reads = core::cell::Cell::new(0);
        let mut counters = Counters::new();
        let (counts, reader) = counters.split(Reads(&reads));
        let PlanBench {
            service,
            mut sockets,
            wire,
            policy,
            stop,
            clock,
        } = plan_bench_diagnosed(right, counts);
        let mut events = TurnMarks(policy.clone());
        let turns = |from: usize, to: usize| {
            let turns = policy.0.borrow()[from..to]
                .iter()
                .filter(|step| **step == Step::Turn)
                .count();
            u32::try_from(turns).unwrap()
        };
        let heard = || policy.0.borrow().len();
        let drive = async {
            let observers = queue_four_each(&mut sockets, &wire).await;
            assert_eq!(reader.take(), Diagnosis::NONE, "off until told");
            assert_eq!(reads.get(), 0);

            reader.switch(Counting::On);
            let on = heard();
            open_port(&wire, Room::Free);
            for observer in observers {
                assert_eq!(result_of(observer).await, Sent::Ended(Outcome::Accepted));
            }
            settle().await;
            let (first, taken) = (reader.take(), heard());
            assert_eq!((first.told, first.turns), (8, turns(on, taken)));
            assert_eq!(reader.take(), Diagnosis::NONE, "taken once");

            let _more = plan_send(&mut sockets[0], b"more").await;
            settle().await;
            // Off: what was counted waits for its taking.
            reader.switch(Counting::Off);
            let off = heard();
            let _late = plan_send(&mut sockets[0], b"late").await;
            settle().await;
            let second = reader.take();
            assert_eq!((second.told, second.turns), (1, turns(taken, off)));

            // Six stages a turn, one tick of this clock each.
            let ticks = |of: &Diagnosis| of.stage_ticks.iter().map(|t| t.count()).sum::<u64>();
            assert_eq!(ticks(&first), 6 * u64::from(first.turns));
            assert_eq!(reads.get(), 7 * u64::from(first.turns + second.turns));
            stop.try_send(()).ok().unwrap();
        };
        let serve = async {
            let mut service = service;
            let _cause = service.run(clock, &mut events).await;
            service.retire()
        };
        let _ended = run_tasks(clock, serve, drive);
    });
}
