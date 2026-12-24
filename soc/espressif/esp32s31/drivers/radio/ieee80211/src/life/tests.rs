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
        self.needs.look(ring, &mut self.mac, &mut self.session)
    }
}

/// Each of the four raises the one signal, which stands however often it is read, falls as it is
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
        2 => {
            bench.asks.raise(SessionAsks::Stop.set());
            bench.look(Signal::Quiet)
        }
        _ => {
            bench.needs.raise();
            bench.look(Signal::Quiet)
        }
    };
    for who in 0..4 {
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
        assert_eq!(bench.look(Signal::Quiet), Signal::Quiet, "{seen:?}");
    }
}
