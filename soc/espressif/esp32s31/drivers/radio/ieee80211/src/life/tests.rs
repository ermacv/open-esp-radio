extern crate std;

use super::*;
use oer_ip_espressif_wifi_mac_block::events::MacInterruptSeenSet;
use oer_portable_values_bounded::Index;
use std::boxed::Box;

use oer_portable_memory_hand_over::{AffineSpscQueue, AffineSpscSender, Latch, LatchRaise};

use crate::transmit::TxAnomaly;

const WALK: Anomaly<u32> = Anomaly::Length { word: 0xbad };
const CHAIN: TxAnomalyRecord = TxAnomalyRecord {
    queue: Index::constant::<2>(),
    observed: TxAnomaly::NoEnd,
};

/// The handler's and the session's latches, each by both ends.
struct Bench {
    needs: Needs<u32, &'static str>,
    mac: MacSeen,
    session: StopNeeded<&'static str>,
    handler: LatchRaise<'static, MacInterruptSeenSet>,
    fatal: AffineSpscSender<'static, u32, 1>,
    failed: AffineSpscSender<'static, &'static str, 1>,
}

fn bench() -> Bench {
    let (handler, seen) = Box::leak(Box::new(Latch::new())).split();
    let (raises, fatal) = Box::leak(Box::new(AffineSpscQueue::new())).split();
    let (failed, asked) = Box::leak(Box::new(AffineSpscQueue::new())).split();
    Bench {
        needs: Needs::new(),
        mac: MacSeen { seen, fatal },
        session: StopNeeded::of(asked),
        handler,
        fatal: raises,
        failed,
    }
}

impl Bench {
    fn begin(&mut self) {
        self.needs.begin(&mut self.mac, &mut self.session);
    }

    /// The session's failure, unless an earlier one lies there.
    fn fails(&mut self) {
        if let Ok(permit) = self.failed.try_reserve() {
            permit.send("a pass");
        }
    }

    fn look(&mut self, ring: Option<Anomaly<u32>>) -> Signal {
        self.hears(ring).0
    }

    fn hears(&mut self, ring: Option<Anomaly<u32>>) -> (Signal, LineIs) {
        let seen = self.mac.take();
        self.needs
            .look(ring, (seen, &mut self.mac), &mut self.session)
    }
}

/// Each of the five raises the one signal, which stands however often it is read, falls as it is
/// answered, and is raised by nothing until the next start. What an ended run left says nothing in
/// the next one.
#[test]
fn each_that_asks_for_a_stop_raises_the_one_signal_until_its_answer() {
    let raise = |bench: &mut Bench, who: usize| match who {
        0 => bench.look(Some(WALK)),
        1 => {
            bench.handler.raise(MacInterruptSeen::FatalAssertion.set());
            bench.look(None)
        }
        4 => {
            bench.handler.raise(MacInterruptSeen::Standing.set());
            bench.look(None)
        }
        2 => {
            bench.fails();
            bench.look(None)
        }
        _ => {
            bench.needs.raise(CHAIN);
            bench.look(None)
        }
    };
    for who in 0..5 {
        let mut bench = bench();
        assert_eq!(raise(&mut bench, who), Signal::Quiet, "{who}: at rest");
        for run in 0..2 {
            bench.begin();
            assert_eq!(bench.look(None), Signal::Quiet, "{who} {run}");
            for _ in 0..2 {
                assert_eq!(raise(&mut bench, who), Signal::Raised, "{who} {run}");
                assert_eq!(bench.look(None), Signal::Raised, "{who} {run}");
            }
            bench.needs.answered();
            assert_eq!(
                raise(&mut bench, who),
                Signal::Quiet,
                "{who} {run}: answered"
            );
            // Left in the latches for the next run to find.
            bench.handler.raise(MacInterruptSeen::FatalAssertion.set());
            bench.fails();
        }
    }
}

/// A chain's end and a receive ask for no stop.
#[test]
fn what_a_run_does_asks_for_no_stop() {
    let mut bench = bench();
    bench.begin();
    for seen in [
        MacInterruptSeen::Received,
        MacInterruptSeen::TxComplete,
        MacInterruptSeen::TxQueueCollision,
        MacInterruptSeen::TxTimeout,
        MacInterruptSeen::Unhandled,
    ] {
        bench.handler.raise(seen.set());
        assert_eq!(bench.hears(None), (Signal::Quiet, LineIs::Left), "{seen:?}");
    }
}

/// The line is opened again behind an entry that saw nothing, and the second such in a row asks for
/// the stop with the line closed. One that saw a cause between them makes the next the first again,
/// also where one look finds both.
#[test]
fn the_second_entry_in_a_row_that_saw_nothing_asks_for_the_stop() {
    let nothing = MacInterruptSeen::Nothing.set();
    let receive = MacInterruptSeen::Received.set();
    let opens = (Signal::Quiet, LineIs::ToOpen);
    let left = (Signal::Quiet, LineIs::Left);
    let mut bench = bench();
    for _ in 0..2 {
        bench.begin();
        let mut hears = |seen: MacInterruptSeenSet| {
            bench.handler.raise(seen);
            bench.hears(None)
        };
        assert_eq!(hears(nothing), opens);
        assert_eq!(hears(receive), left);
        assert_eq!(hears(nothing), opens);
        assert_eq!(hears(receive.union(nothing)), opens, "a receive before it");
        assert_eq!(hears(MacInterruptSeenSet::EMPTY), left, "no entry between");
        assert_eq!(hears(nothing), (Signal::Raised, LineIs::Left));
        assert_eq!(
            hears(MacInterruptSeenSet::EMPTY),
            (Signal::Raised, LineIs::Left)
        );
        bench.needs.answered();
    }
}

/// A line that a cause closed for good is not opened again, whatever was seen before it.
#[test]
fn a_line_closed_for_the_stop_stays_closed() {
    for stands in [MacInterruptSeen::FatalAssertion, MacInterruptSeen::Standing] {
        let mut bench = bench();
        bench.begin();
        bench
            .handler
            .raise(MacInterruptSeen::Nothing.set().union(stands.set()));
        assert_eq!(bench.hears(None), (Signal::Raised, LineIs::Left));
    }
}

/// The record of a stop has each observer's word apart, two in one look and one behind the other. It outlives the runs
/// behind it and their stops that the host asks for, and begins anew with the next that the port asks for itself.
#[test]
fn the_record_has_what_each_saw_until_the_next_stop_of_the_port_s_own() {
    let mut bench = bench();
    assert_eq!(bench.needs.record().stops, 0);
    bench.begin();
    // All in one look, and the transmit device's between two.
    let Ok(permit) = bench.fatal.try_reserve() else {
        panic!("nothing lies there");
    };
    permit.send(0x20_0000);
    bench.handler.raise(MacInterruptSeen::FatalAssertion.set());
    bench.fails();
    let _ = bench.look(Some(WALK));
    bench.needs.raise(CHAIN);
    bench.handler.raise(MacInterruptSeen::Standing.set());
    let _ = bench.look(None);
    let seen = MacInterruptSeen::FatalAssertion.set();
    let all = StopRecord {
        stops: 1,
        last: Observed {
            handler: Some(HandlerSaw {
                seen: seen.union(MacInterruptSeen::Standing.set()),
                raw: Some(0x20_0000),
            }),
            ring: Some(WALK),
            transmit: Some(CHAIN),
            session: Some("a pass"),
        },
    };
    assert_eq!(*bench.needs.record(), all);
    bench.needs.answered();
    // Behind the answer nobody asks, a run that the host stops has nothing to tell.
    bench.needs.raise(CHAIN);
    bench.begin();
    let _ = bench.look(None);
    bench.needs.answered();
    bench.begin();
    assert_eq!(*bench.needs.record(), all);
    let _ = bench.look(Some(WALK));
    let walk = Observed {
        ring: Some(WALK),
        ..Observed::NOTHING
    };
    let second = StopRecord {
        stops: 2,
        last: walk,
    };
    assert_eq!(*bench.needs.record(), second);
}
