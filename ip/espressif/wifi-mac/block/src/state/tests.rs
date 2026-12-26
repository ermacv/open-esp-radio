//! What each change of state writes, in its order, against the same operations made one by one; the
//! reset's line stands among the accesses as a mark.

use oer_portable_machine_mmio::{Block, Fence, ResetLine, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Read, compare_runs};
use oer_portable_time_contracts_settle::{Settle, hold};

use super::{AtReset, Open, Prepared, Unreset};
use crate::receive::tests::region;
use crate::receive::{Limits, ReceiveWalker, WalkerEdge};
use crate::registers::{RxDma, resets, rx_control::WalkerEnable};
use crate::{MAC_STOP_HOLD, Mac, TX_POWER_ENTRY_COUNT, TxPowerIndex, TxPowerPair, TxPowerTable};

/// The line's two steps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Line {
    Held,
    LetGo,
}

type Log = JournalLog<fn(&Read) -> u32, Line>;
type Placed<'l> = Hooked<'l, Log>;

/// The line of the MAC's reset, whose steps are marks of the journal.
struct Reset<'l>(&'l Log);

impl ResetLine<resets::Mac> for Reset<'_> {
    fn assert(&self) {
        self.0.mark(Line::Held);
    }
    fn release(&self) {
        self.0.mark(Line::LetGo);
    }
}

/// `run` over the MAC, its walker's words and its line.
fn over(
    log: &mut Log,
    fill: u32,
    run: impl for<'l> FnOnce(&'l Log, Mac<Placed<'l>>, RxDma<Placed<'l>>),
) {
    let memory = log.block(region(), fill);
    let log = &*log;
    let walker = RxDma::new(Block::hooked(log, memory).expect("the memory holds the block"));
    run(log, Mac::hooked(log, memory), walker);
}

/// The two runs are the same accesses, fences, asks of the time and steps of the line.
fn same(
    states: impl for<'l> Fn(&'l Log, Mac<Placed<'l>>, RxDma<Placed<'l>>),
    expected: impl for<'l> Fn(&'l Log, Mac<Placed<'l>>, RxDma<Placed<'l>>),
) {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || Read::written as fn(&Read) -> u32,
            |log| over(log, fill, &states),
            |log| over(log, fill, &expected),
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

/// The walker's enable cleared, then a fence.
fn walker_off(walker: &mut RxDma<Placed<'_>>) {
    walker.modify_rx_control(|w| {
        w.set_walker_enable(WalkerEnable::Disabled);
    });
    walker.order(Fence::All);
}

#[test]
fn a_reset_is_a_pulse_of_the_line_and_a_preparation_switches_the_walker_off() {
    same(
        |log, mac, walker| {
            let reset = Unreset::of(mac).first_reset(&Reset(log));
            let _prepared = reset.prepared(&mut ReceiveWalker::new(walker, Limits::round(0..0)));
        },
        |log, _, mut walker| {
            log.mark(Line::Held);
            log.mark(Line::LetGo);
            walker_off(&mut walker);
        },
    );
}

#[test]
fn an_opening_writes_the_powers_before_the_gates() {
    let powers = TxPowerTable::new([(); TX_POWER_ENTRY_COUNT].map(|()| TxPowerPair {
        primary: TxPowerIndex::new(9),
        alternate: TxPowerIndex::new(-1),
    }));
    same(
        |_, mac, _| {
            let _open = Prepared::of_modelled(mac).open(&powers);
        },
        |_, mut mac, _| {
            mac.init_transmit_power(&powers);
            mac.open_core();
        },
    );
}

/// The walker's edge, the banks closed, the request and its hold, and the pulse behind them.
#[test]
fn a_halted_mac_is_reset_behind_the_edge_the_banks_and_the_request() {
    same(
        |log, mac, walker| {
            let edge =
                WalkerEdge::of_modelled_ring(&mut ReceiveWalker::new(walker, Limits::round(0..0)));
            let halted = Open::of_modelled(mac).halt(edge, log);
            let _reset: AtReset<_> = halted.reset(&Reset(log));
        },
        |log, mut mac, mut walker| {
            walker_off(&mut walker);
            mac.close_interrupts();
            mac.request_stop_without_power_save();
            hold(Settle::new(MAC_STOP_HOLD, log));
            log.mark(Line::Held);
            log.mark(Line::LetGo);
        },
    );
}

/// What was given up before its core opened is reset with nothing written first.
#[test]
fn a_mac_given_up_is_reset_alone() {
    same(
        |log, mac, _| {
            let _reset = Prepared::of_modelled(mac).give_up().reset(&Reset(log));
        },
        |log, _, _| {
            log.mark(Line::Held);
            log.mark(Line::LetGo);
        },
    );
}
