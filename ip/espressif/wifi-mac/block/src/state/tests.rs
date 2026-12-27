//! What each change of state writes, in its order, against the same operations made one by one; the
//! reset's line stands among the accesses as a mark.

use oer_portable_machine_mmio::{Block, Fence, ResetLine, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Read, compare_runs};
use oer_portable_time_contracts_settle::{Settle, hold};

use super::{Addresses, AtReset, Beside, Look, Open, Prepared, Ready, Starting, Unreset};
use crate::receive::tests::region;
use crate::receive::{Limits, ReceiveWalker, WalkerEdge};
use crate::registers::{RxDma, dictionaries::Interface, resets, rx_control::WalkerEnable};
use crate::{
    ColdPriorities, DelaySlot, MAC_STOP_HOLD, Mac, MacAddress, Pti, TX_POWER_ENTRY_COUNT,
    TxPowerIndex, TxPowerPair, TxPowerTable,
};

/// What stands among the accesses: the line's two steps, and what a configuration asks of what lies
/// beside the MAC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Line {
    Held,
    LetGo,
    Delay,
    LowRateOff,
    SlowClock,
    Priorities,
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
fn a_reset_is_a_pulse_of_the_line_and_a_start_switches_the_walker_off_first() {
    same(
        |log, mac, walker| {
            let reset = Unreset::of(mac).first_reset(&Reset(log));
            let _starting = reset.start(&mut ReceiveWalker::new(walker, Limits::round(0..0)));
        },
        |log, mut mac, mut walker| {
            log.mark(Line::Held);
            log.mark(Line::LetGo);
            walker_off(&mut walker);
            mac.request_cold_start();
        },
    );
}

/// What lies beside the MAC, each question a mark, each answer another number.
struct Asked<'l>(&'l Log);

const DELAY: DelaySlot = DelaySlot::from_random(14);

/// The priorities, no two that stand beside each other the same.
fn priorities() -> ColdPriorities {
    let pti = |number| Pti::new(number).expect("four bits");
    ColdPriorities {
        receive_ack: pti(1),
        default: pti(2),
        trigger_based: [3, 4, 5, 6, 7, 8, 9].map(pti),
        beamforming: [10, 11, 12].map(pti),
        multi_target: [13, 14].map(pti),
    }
}

impl Beside for Asked<'_> {
    fn delay(&mut self) -> DelaySlot {
        self.0.mark(Line::Delay);
        DELAY
    }
    fn low_rate_off(&mut self) {
        self.0.mark(Line::LowRateOff);
    }
    fn follow_slow_clock(&mut self) {
        self.0.mark(Line::SlowClock);
    }
    fn priorities(&mut self) -> ColdPriorities {
        self.0.mark(Line::Priorities);
        priorities()
    }
}

/// The configuration makes each of its operations once, in the vendor's order, and asks what lies
/// beside the MAC where the vendor does.
///
/// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_init`, from the ready edge to the
/// coexistence's priorities; the core's hold is this unit's.
#[test]
fn a_configuration_makes_each_operation_once_in_its_order() {
    const STATION: MacAddress = MacAddress::new([2, 0, 0, 0, 0, 1]);
    const ACCESS_POINT: MacAddress = MacAddress::new([2, 0, 0, 0, 0, 2]);
    same(
        |log, mac, walker| {
            let addresses = Addresses {
                station: STATION,
                access_point: ACCESS_POINT,
            };
            let mut walker = ReceiveWalker::new(walker, Limits::round(0..0));
            let _prepared = Ready(mac).configure(&mut walker, &mut Asked(log), addresses);
        },
        |log, mut mac, mut walker| {
            mac.hold();
            mac.init_txrx_prefix();
            log.mark(Line::Delay);
            mac.init_txrx_callbacks(DELAY);
            mac.init_txrx_suffix();
            walker.modify_rx_control(|w| {
                w.set_walker_enable(WalkerEnable::Disabled);
            });
            mac.init_receive_policies();
            mac.init_he_prefix();
            mac.init_he_suffix();
            mac.init_last_rx_buffer();
            log.mark(Line::LowRateOff);
            mac.set_bb_rx_hang_time();
            mac.initialize_crypto_bypass();
            mac.init_antenna();
            mac.init_tail();
            walker.modify_rx_control(|w| {
                w.set_rxbuf_reload_use_hw_beacon_enable();
            });
            log.mark(Line::SlowClock);
            log.mark(Line::Priorities);
            mac.init_priorities(priorities());
            mac.publish_address(Interface::Station, STATION);
            mac.publish_address(Interface::AccessPoint, ACCESS_POINT);
            mac.disable_receive_policies();
        },
    );
}

/// The handshake's word is read once a look, and says whether the MAC is ready.
#[test]
fn a_look_reads_the_answer_once() {
    for (fill, comes) in [(0, false), (u32::MAX, true)] {
        let mut log = Log::marked(Read::written as fn(&Read) -> u32);
        over(&mut log, fill, |log, mac, _| {
            let looked = Starting(mac).look();
            assert_eq!(matches!(looked, Look::Ready(_)), comes);
            assert_eq!(log.accesses().len(), 1);
        });
    }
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
