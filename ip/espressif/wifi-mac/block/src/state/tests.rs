//! What each change of state writes, in its order, against the same operations made one by one; the
//! reset's line stands among the accesses as a mark.

use oer_ip_espressif_wifi_mac_model::activity::{BusyFor, MacActivityModel};
use oer_portable_machine_mmio::{Block, Fence, Placement, ResetLine, Shut, hook::Hooked};
use oer_portable_machine_model::{JournalLog, OneBlock, Read, RunDuration, compare_runs};
use oer_portable_time_contracts_settle::{Settle, SettleLimit, hold};
use oer_portable_time_values::Duration;

use super::{Addresses, AtReset, Beside, Look, Open, Prepared, Ready, Starting, Unreset};
use crate::receive::tests::{Unit, region};
use crate::receive::{Limits, ReceiveWalker, WalkerEdge};
use crate::registers::{
    RxDma, dictionaries::Interface, resets, rx_control::WalkerEnable,
    rx_csi_control::RxUnitsPerInterrupt,
};
use crate::{
    ColdPriorities, DelaySlot, LastBufferRule, LastBufferRules, MAC_STOP_HOLD, Mac, MacAddress,
    Pti, TX_POWER_ENTRY_COUNT, TxPowerIndex, TxPowerPair, TxPowerTable,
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
}

type Log = JournalLog<fn(&Read) -> u32, Line>;
type Placed<'l> = Hooked<'l, Log, Unit>;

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
    log.fill(fill);
    let log = &*log;
    let walker = RxDma::new(Block::hooked_at(log, Unit));
    run(log, Mac::hooked(log), walker);
}

/// The two runs are the same accesses, fences, asks of the time and steps of the line.
fn same(
    states: impl for<'l> Fn(&'l Log, Mac<Placed<'l>>, RxDma<Placed<'l>>),
    expected: impl for<'l> Fn(&'l Log, Mac<Placed<'l>>, RxDma<Placed<'l>>),
) {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || (|read| read.word) as fn(&Read) -> u32,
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
            let reset = Unreset::of_modelled(mac).first_reset(&Reset(log));
            let _starting = reset.start(&mut ReceiveWalker::new(
                Shut::new(walker),
                Limits::round(0..0),
            ));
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

/// A table of one rule.
const LAST_BUFFER: LastBufferRules =
    LastBufferRules::new(&[LastBufferRule::in_body::<6, 2>([0x08, 0x06])]);

/// The priorities, no two that stand beside each other the same.
const PRIORITIES: ColdPriorities = ColdPriorities {
    receive_ack: pti::<1>(),
    default: pti::<2>(),
    trigger_based: [
        pti::<3>(),
        pti::<4>(),
        pti::<5>(),
        pti::<6>(),
        pti::<7>(),
        pti::<8>(),
        pti::<9>(),
    ],
    beamforming: [pti::<10>(), pti::<11>(), pti::<12>()],
    multi_target: [pti::<13>(), pti::<14>()],
};

const fn pti<const NUMBER: u32>() -> Pti {
    Pti::from_bits(oer_portable_values_bounded::bits::U32::constant::<NUMBER>())
}

impl<P: Placement> Beside<P> for Asked<'_> {
    const PRIORITIES: ColdPriorities = PRIORITIES;
    const LAST_BUFFER: LastBufferRules = LAST_BUFFER;

    fn delay(&mut self) -> DelaySlot {
        self.0.mark(Line::Delay);
        DELAY
    }
    fn low_rate_off(&mut self, _mac: &Mac<P>) {
        self.0.mark(Line::LowRateOff);
    }
    fn follow_slow_clock(&mut self, _mac: &Mac<P>) {
        self.0.mark(Line::SlowClock);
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
            let mut walker = ReceiveWalker::new(Shut::new(walker), Limits::round(0..0));
            let _prepared = Ready(mac).configure(
                &mut walker,
                &mut Asked(log),
                addresses,
                RxUnitsPerInterrupt::Four,
            );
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
            mac.set_he_packet_padding();
            mac.init_last_rx_buffer(LAST_BUFFER);
            log.mark(Line::LowRateOff);
            mac.set_bb_rx_hang_time();
            mac.initialize_crypto_bypass();
            mac.init_antenna();
            mac.init_tail(RxUnitsPerInterrupt::Four);
            walker.modify_rx_control(|w| {
                w.set_rxbuf_reload_use_hw_beacon_enable();
            });
            log.mark(Line::SlowClock);
            mac.init_priorities(PRIORITIES);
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
        let mut log = Log::marked((|read| read.word) as fn(&Read) -> u32);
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
            let edge = WalkerEdge::of_modelled_ring(&mut ReceiveWalker::new(
                Shut::new(walker),
                Limits::round(0..0),
            ));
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

/// The MAC over a fresh journal whose activity stays busy as `busy` says.
fn quieted(
    busy: BusyFor,
    run: impl for<'l> FnOnce(&'l Active, &mut Open<Hooked<'l, Active, Unit>>),
) -> Active {
    let log = JournalLog::marked(MacActivityModel::new(
        region(),
        busy,
        OneBlock(&oer_ip_espressif_testing_words::WIFI_MAC),
    ));
    {
        let log = &log;
        run(log, &mut Open::of_modelled(Mac::hooked(log)));
    }
    log
}

type Active = JournalLog<MacActivityModel<OneBlock>, Line>;

fn writes(log: &Active) -> usize {
    let write = |access: &&oer_portable_machine_model::Access| {
        access.direction == oer_portable_machine_model::Direction::Write
    };
    log.accesses().iter().filter(write).count()
}

/// A quiet writes its request alone, and is over no sooner than the
/// vendor's two waits after it, nor later than its named bound.
#[test]
fn a_quiet_asks_once_and_waits_until_the_mac_is_idle() {
    for (busy, least) in [(0, 25), (12, 25), (20, 25), (30, 35), (39, 44)] {
        quieted(BusyFor::Time(RunDuration::from_micros(busy)), |log, mac| {
            assert_eq!(mac.quiet(log), Ok(()), "busy for {busy}");
            assert_eq!(writes(log), 1);
            let passed = log.time().now().as_micros();
            assert!(passed >= least, "busy for {busy}: over at {passed}");
            // The bound, and the samples that begin the three settles.
            assert!(passed <= 45 + 6, "busy for {busy}: over at {passed}");
        });
    }
}

/// The request the quiet makes is the vendor's whole one, and its release
/// gives the word back.
#[test]
fn a_quiet_and_its_release_leave_the_control_word_as_it_was() {
    /// A hold of `micros` on the run's time, as an expectation writes one.
    fn held(log: &Active, micros: u64) {
        let limit = SettleLimit::new(Duration::from_micros(micros));
        hold(Settle::new(limit.expect("a settle's length"), log));
    }
    let made = quieted(BusyFor::Time(RunDuration::ZERO), |log, mac| {
        mac.quiet(log).expect("the MAC goes idle");
        mac.release_stop_without_power_save();
    });
    let expected = quieted(BusyFor::Time(RunDuration::ZERO), |log, mac| {
        mac.request_stop_without_power_save();
        held(log, 20);
        // The activity read when the hold ends: a MAC idle then is not
        // asked again.
        let _ = mac.activity();
        // `hal_mac_deinit`'s last wait.
        held(log, 5);
        mac.release_stop_without_power_save();
    });
    assert_eq!(made.entries(), expected.entries());
}

/// A MAC that never goes idle is told, with what it read last, in the same
/// bound; the request stands.
#[test]
fn a_mac_that_stays_busy_is_told_within_the_bound() {
    quieted(BusyFor::Ever, |log, mac| {
        let busy = mac.quiet(log).expect_err("the MAC stays busy");
        assert!(!busy.activity.is_idle());
        assert_ne!(busy.activity.number(), 0);
        assert!(log.time().now().as_micros() <= 40 + 5);
        assert_eq!(writes(log), 1);
    });
}
