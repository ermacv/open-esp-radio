//! The MAC's run over the HAL's own registers, placed on a journal: the
//! order of a stop's writes, the quiet and its release, and a MAC that does
//! not go idle.

extern crate std;

use oer_ip_espressif_wifi_mac_block::{TX_POWER_ENTRY_COUNT, TxPowerIndex, TxPowerPair};
use oer_portable_machine_model::{Access, AsWritten, Direction, JournalLog, Region, Unmarked};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{HaltedMac, OpenMac, WifiOn};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::{WalkerEdge, WalkerEnabled};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::channel::model::{
    BusyFor, MacActivityModel,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{
    MacParts, with_mac_parts,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::tx_queue::NoTransmit;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    JournalPlacement, RadioMemories,
};
use std::vec::Vec;

use super::*;
use crate::NoHandler;

type Model = MacActivityModel<AsWritten>;
type Log = JournalLog<Model, Unmarked>;
type Placement<'l> = JournalPlacement<'l, Model, Unmarked>;
type TestRun<'l> = MacRun<Placement<'l>, NoTransmit>;

const READY: BusyFor = BusyFor::Time(Duration::from_micros(3));

/// `body` over the parts of a run on a fresh journal whose words are `fill`.
fn over<R>(
    busy: BusyFor,
    fill: u32,
    body: impl for<'l> FnOnce(&'l Log, MacParts<'l, Model, Unmarked>) -> R,
) -> R {
    let mut log = Log::new(MacActivityModel::new(busy, AsWritten));
    let memories = RadioMemories::new(&mut log, fill);
    let log = &log;
    with_mac_parts(log, memories, |parts| body(log, parts))
        .expect("each memory holds its block's window")
}

/// The writes `log` holds from access `from` on.
fn writes(log: &Log, from: usize) -> Vec<Access> {
    log.accesses()
        .into_iter()
        .skip(from)
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// Where `steps` were made.
fn places(steps: &[Access]) -> Vec<(Region, u32)> {
    steps
        .iter()
        .map(|step| (step.region, step.offset.get()))
        .collect()
}

/// The writes `body` makes.
fn writes_of(log: &Log, body: impl FnOnce()) -> Vec<Access> {
    let from = log.accesses().len();
    body();
    writes(log, from)
}

/// A run up over the parts, which sends nothing, its walker taken as started.
fn up(access: RadioAccess<Placement<'_>>) -> TestRun<'_> {
    MacRun::start(
        OpenMac::for_journal(access).without_transmit(),
        &WalkerEnabled::of_modelled_ring(),
    )
}

/// A stop's writes are its steps' in their order: the walker's edge, the
/// station's TBTT and TSF and the access point's TSF, the MAC's banks closed and
/// cleared with its request, the block's reset last. The
/// words begin as ones, as if every beat ran and every cause was enabled, and
/// end as each step leaves them.
#[test]
fn a_stop_closes_the_banks_behind_the_edge_and_resets_the_block_last() {
    let one_by_one = over(READY, u32::MAX, |log, parts| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let mut steps = Vec::new();
        let mut mac = OpenMac::for_journal(access);
        let mut edge = None;
        steps.extend(writes_of(log, || {
            edge = Some(WalkerEdge::of_modelled_ring(&mut walker));
        }));
        let mut timers = writes_of(log, || mac.wifi_mac_hal().stop_station_tbtt());
        timers.extend(writes_of(log, || mac.wifi_mac_hal().stop_station_tsf()));
        timers.extend(writes_of(log, || {
            mac.wifi_mac_hal().stop_access_point_tsf()
        }));
        let mut halted = None;
        let halt = writes_of(log, || {
            let edge = edge.take().expect("the edge was made");
            halted = Some(HaltedMac::halt(mac, edge, log));
        });
        // The halt makes the three itself, first of all: they are not made twice.
        let (stops, rest) = halt.split_at(timers.len());
        assert_eq!(places(stops), places(&timers));
        assert!(!rest.is_empty());
        steps.extend(timers);
        steps.extend(rest);
        steps.extend(writes_of(log, || {
            let halted = halted.take().expect("the MAC was halted");
            let _reset =
                WifiOn::for_journal(&mut radio).reset_halted(halted, PhyChannelWidth::Mhz20);
        }));
        (steps, log.memories())
    });
    let whole = over(READY, u32::MAX, |log, parts| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let run = up(access);
        // The words again as the other journal's stop finds them.
        let from = log.accesses().len();
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = run.halt(&NoHandler, edge, log);
        let _reset = WifiOn::for_journal(&mut radio).reset_halted(halted, PhyChannelWidth::Mhz20);
        (writes(log, from), log.memories())
    });
    assert_eq!(places(&whole.0), places(&one_by_one.0));
    let words = |(steps, memories): &(Vec<Access>, Vec<(_, Vec<u32>)>)| -> Vec<u32> {
        steps
            .iter()
            .filter_map(|step| {
                let (_, words) = memories.iter().find(|(region, _)| *region == step.region)?;
                words.get(step.offset.get() as usize / 4).copied()
            })
            .collect()
    };
    assert_eq!(words(&whole), words(&one_by_one));
}

/// The quiet and its release, as the view offers them: up, quiet, up.
#[test]
fn a_quiet_run_offers_its_release_and_a_released_one_its_quiet() {
    over(READY, 0, |log, parts| {
        let MacParts { access, .. } = parts;
        let mut run = up(access);
        for _ in 0..2 {
            let Run::Up(up) = run.now() else {
                panic!("the MAC runs")
            };
            let _quiet = up.quiet_unsent(log).expect("the MAC goes idle");
            let Run::Quiet(quiet) = run.now() else {
                panic!("the MAC is quiet")
            };
            let _up = quiet.resume(&powers());
        }
        assert!(matches!(run.now(), Run::Up(_)));
    });
}

/// A table that no word of the MAC holds.
fn powers() -> TxPowerTable {
    let power = TxPowerIndex::new(5);
    TxPowerTable::new(
        [TxPowerPair {
            primary: power,
            alternate: power,
        }; TX_POWER_ENTRY_COUNT],
    )
}

/// A run whose MAC is quiet.
fn quiet<'l>(log: &Log, access: RadioAccess<Placement<'l>>) -> TestRun<'l> {
    let mut run = up(access);
    let Run::Up(up) = run.now() else {
        panic!("the MAC runs")
    };
    let _quiet = up.quiet_unsent(log).expect("the MAC goes idle");
    run
}

/// The powers of the channel are in the MAC's words before it is let go.
#[test]
fn a_quiet_mac_takes_the_powers_before_it_runs() {
    let whole = over(READY, 0, |log, MacParts { access, .. }| {
        let mut run = quiet(log, access);
        writes_of(log, || {
            let Run::Quiet(quiet) = run.now() else {
                panic!("the MAC is quiet")
            };
            let _up = quiet.resume(&powers());
        })
    });
    let one_by_one = over(READY, 0, |log, MacParts { access, .. }| {
        let mut run = quiet(log, access);
        writes_of(log, || {
            run.open().set_powers(&powers());
            run.open().resume();
        })
    });
    assert!(!whole.is_empty());
    assert_eq!(whole, one_by_one);
}

/// A MAC that does not go idle leaves a run that offers nothing, and its halt
/// goes as a healthy one's.
#[test]
fn a_busy_mac_leaves_a_run_that_only_halts() {
    over(BusyFor::Ever, 0, |log, parts| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let mut run = up(access);
        let Run::Up(up) = run.now() else {
            panic!("the MAC runs")
        };
        assert!(up.quiet_unsent(log).is_err());
        assert!(matches!(run.now(), Run::Out));
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = run.halt(&NoHandler, edge, log);
        let _reset = WifiOn::for_journal(&mut radio).reset_halted(halted, PhyChannelWidth::Mhz20);
    });
}

/// A run's start clears and opens the MAC's banks before the MAC receives: what it raises then is
/// this run's.
#[test]
fn a_start_opens_the_banks_before_the_receive() {
    let mut steps = Vec::new();
    over(READY, u32::MAX, |log, parts| {
        let mut open = OpenMac::for_journal(parts.access).without_transmit();
        steps.extend(writes_of(log, || open.open_interrupts()));
        steps.extend(writes_of(log, || {
            open.start_receive(&WalkerEnabled::of_modelled_ring());
        }));
    });
    over(READY, u32::MAX, |log, parts| {
        let MacParts { access, .. } = parts;
        let made = writes_of(log, || {
            let open = OpenMac::for_journal(access).without_transmit();
            let run = MacRun::start(open, &WalkerEnabled::of_modelled_ring());
            drop(run);
        });
        assert_eq!(made.get(..steps.len()), Some(steps.as_slice()));
    });
}

/// A run let go stops the MAC's three timers, which no reset of its block reaches, whichever of them
/// ran, and writes nothing else.
#[test]
fn a_run_let_go_stops_the_timers() {
    let stops = over(READY, u32::MAX, |log, parts| {
        let mut mac = OpenMac::for_journal(parts.access);
        let stops = writes_of(log, || mac.wifi_mac_hal().stop_station_tbtt())
            .into_iter()
            .chain(writes_of(log, || mac.wifi_mac_hal().stop_station_tsf()))
            .chain(writes_of(log, || {
                mac.wifi_mac_hal().stop_access_point_tsf()
            }))
            .collect::<Vec<_>>();
        assert!(!stops.is_empty());
        stops
    });
    over(READY, u32::MAX, |log, parts| {
        let run = up(parts.access);
        assert_eq!(writes_of(log, || drop(run)), stops);
    });
}

/// A MAC that went through its halt has nothing left to stop: its registers let go at rest, whose
/// clock may be closed, touch nothing.
#[test]
fn a_halted_mac_let_go_touches_nothing() {
    over(READY, u32::MAX, |log, parts| {
        let MacParts {
            access, mut walker, ..
        } = parts;
        let run = up(access);
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = run.halt(&NoHandler, edge, log);
        let from = log.accesses().len();
        drop(halted);
        assert_eq!(log.accesses().len(), from);
    });
}

/// A start opens nothing of the power bank: no run touches its words.
#[test]
fn a_run_leaves_the_power_bank_closed() {
    over(READY, 0, |log, parts| {
        let MacParts {
            access,
            mut walker,
            mut power,
            ..
        } = parts;
        let bank: Vec<_> = {
            let from = log.accesses().len();
            power.clear_standing_power_interrupts();
            let touched = log.accesses().into_iter().skip(from);
            touched
                .map(|access| (access.region, access.offset))
                .collect()
        };
        let from = log.accesses().len();
        let run = up(access);
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let _halted = run.halt(&NoHandler, edge, log);
        let made = log.accesses().split_off(from);
        assert!(
            made.iter()
                .all(|access| !bank.contains(&(access.region, access.offset)))
        );
    });
}
