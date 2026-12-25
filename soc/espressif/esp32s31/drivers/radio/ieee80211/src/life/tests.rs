extern crate std;

use super::*;
use std::boxed::Box;

use oer_portable_memory_hand_over::{AffineSpscQueue, Latch, LatchRaise};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::MacInterruptSeenSet;

use crate::link::{Asks, SessionAsks};

/// The handler's and the session's latches, each by both ends.
struct Bench {
    needs: Needs,
    mac: MacSeen,
    session: StopNeeded,
    handler: LatchRaise<MacInterruptSeenSet>,
    asks: LatchRaise<Asks>,
}

fn bench() -> Bench {
    let (handler, seen) = Box::leak(Box::new(Latch::new())).split();
    let (_, fatal) = Box::leak(Box::new(AffineSpscQueue::new())).split();
    let (asks, asked) = Box::leak(Box::new(Latch::new())).split();
    Bench {
        needs: Needs::new(),
        mac: MacSeen { seen, fatal },
        session: StopNeeded::of(asked),
        handler,
        asks,
    }
}

impl Bench {
    fn begin(&mut self) {
        self.needs.begin(&mut self.mac, &mut self.session);
    }

    fn look(&mut self, ring: Signal) -> Signal {
        self.hears(ring).0
    }

    fn hears(&mut self, ring: Signal) -> (Signal, LineIs) {
        self.needs.look(ring, &mut self.mac, &mut self.session)
    }
}

/// Each of the five raises the one signal, which stands however often it is read, falls as it is
/// answered, and is raised by nothing until the next start. What an ended run left says nothing in
/// the next one.
#[test]
fn each_that_asks_for_a_stop_raises_the_one_signal_until_its_answer() {
    let raise = |bench: &mut Bench, who: usize| match who {
        0 => bench.look(Signal::Raised),
        1 => {
            bench.handler.raise(MacInterruptSeen::FatalAssertion.set());
            bench.look(Signal::Quiet)
        }
        4 => {
            bench.handler.raise(MacInterruptSeen::Standing.set());
            bench.look(Signal::Quiet)
        }
        2 => {
            bench.asks.raise(SessionAsks::Stop.set());
            bench.look(Signal::Quiet)
        }
        _ => {
            bench.needs.raise();
            bench.look(Signal::Quiet)
        }
    };
    for who in 0..5 {
        let mut bench = bench();
        assert_eq!(raise(&mut bench, who), Signal::Quiet, "{who}: at rest");
        for run in 0..2 {
            bench.begin();
            assert_eq!(bench.look(Signal::Quiet), Signal::Quiet, "{who} {run}");
            for _ in 0..2 {
                assert_eq!(raise(&mut bench, who), Signal::Raised, "{who} {run}");
                assert_eq!(bench.look(Signal::Quiet), Signal::Raised, "{who} {run}");
            }
            bench.needs.answered();
            assert_eq!(
                raise(&mut bench, who),
                Signal::Quiet,
                "{who} {run}: answered"
            );
            // Left in the latches for the next run to find.
            bench.handler.raise(MacInterruptSeen::FatalAssertion.set());
            bench.asks.raise(SessionAsks::Stop.set());
        }
    }
}

/// A chain's end and a receive ask for no stop.
#[test]
fn what_a_run_does_asks_for_no_stop() {
    let mut bench = bench();
    bench.begin();
    for seen in [
        MacInterruptSeen::RxSuccess,
        MacInterruptSeen::Auxiliary,
        MacInterruptSeen::TxComplete,
        MacInterruptSeen::TxQueueCollision,
        MacInterruptSeen::TxTimeout,
        MacInterruptSeen::Unhandled,
    ] {
        bench.handler.raise(seen.set());
        assert_eq!(
            bench.hears(Signal::Quiet),
            (Signal::Quiet, LineIs::Left),
            "{seen:?}"
        );
    }
}

/// The line is opened again behind an entry that saw nothing, and the second such in a row asks for
/// the stop with the line closed. One that saw a cause between them makes the next the first again,
/// also where one look finds both.
#[test]
fn the_second_entry_in_a_row_that_saw_nothing_asks_for_the_stop() {
    let nothing = MacInterruptSeen::Nothing.set();
    let receive = MacInterruptSeen::RxSuccess.set();
    let opens = (Signal::Quiet, LineIs::ToOpen);
    let left = (Signal::Quiet, LineIs::Left);
    let mut bench = bench();
    for _ in 0..2 {
        bench.begin();
        let mut hears = |seen: MacInterruptSeenSet| {
            bench.handler.raise(seen);
            bench.hears(Signal::Quiet)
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
        assert_eq!(bench.hears(Signal::Quiet), (Signal::Raised, LineIs::Left));
    }
}
