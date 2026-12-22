//! The MAC's run over the HAL's own registers, placed on a journal: the
//! order of a stop's writes, the quiet and its release, and a MAC that does
//! not go idle.

extern crate std;

use oer_chips_esp32s31_hal::radio::ieee80211::client::{HaltedMac, ResetMac};
use oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::{WalkerEdge, WalkerEnabled};
use oer_chips_esp32s31_hal::radio::ieee80211::init::MAC_STATION_INTERRUPT_MASK;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::channel::model::{
    BusyFor, MacActivityModel,
};
use oer_chips_esp32s31_hal::radio::ieee80211::registers::journal::{MacParts, with_mac_parts};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxQueues;
use oer_chips_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
use oer_chips_esp32s31_hal::radio::phy::registers::journal::{JournalPlacement, RadioMemories};
use oer_portable_time::Duration;
use oer_tools_test_journal::{Access, AsWritten, Direction, JournalLog, Unmarked};
use std::vec::Vec;

use super::*;
use crate::{Masked, Unmasked};

type Model = MacActivityModel<AsWritten>;
type Log = JournalLog<Model, Unmarked>;
type Placement<'l> = JournalPlacement<'l, Model, Unmarked>;
type Power<'l> = MacPowerInterruptRegisters<Placement<'l>>;
type TestRun<'e, 'l> = MacRun<'e, Power<'l>, Placement<'l>>;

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

/// The writes `body` makes.
fn writes_of(log: &Log, body: impl FnOnce()) -> Vec<Access> {
    let from = log.accesses().len();
    body();
    writes(log, from)
}

/// A run up over the parts, its queues' idle rights and its walker taken as
/// started.
fn up<'e, 'l>(
    access: RadioAccess<Placement<'l>>,
    clocks: WifiClocksOn,
    power: &'e mut Power<'l>,
) -> TestRun<'e, 'l> {
    MacRun::start(
        access,
        clocks,
        Masked::take(power).publish(PowerEvents::StationTbtt),
        &WalkerEnabled::of_modelled_ring(),
    )
}

/// A stop's writes are its steps' in their order: the MAC bank masked before
/// anything else, the walker's edge, the station's TBTT and TSF and the access
/// point's TSF, the power bank, the MAC's request, the block's reset last. The
/// words begin as ones, as if every beat ran and every cause was enabled, and
/// end as each step leaves them.
#[test]
fn a_stop_masks_the_bank_first_and_resets_the_block_last() {
    let one_by_one = over(READY, u32::MAX, |log, parts| {
        let MacParts {
            mut radio,
            mut access,
            clocks,
            mut walker,
            mut bank,
            mut power,
        } = parts;
        let mut steps = Vec::new();
        steps.extend(writes_of(log, || bank.mask_all_mac_interrupts()));
        let mut edge = None;
        steps.extend(writes_of(log, || {
            edge = Some(WalkerEdge::of_modelled_ring(&mut walker));
        }));
        steps.extend(writes_of(log, || access.stop_station_tbtt()));
        steps.extend(writes_of(log, || access.wifi_mac_hal().stop_station_tsf()));
        steps.extend(writes_of(log, || {
            access.wifi_mac_hal().stop_access_point_tsf();
        }));
        steps.extend(writes_of(log, || power.mask_all_power_interrupts()));
        let mut halted = None;
        steps.extend(writes_of(log, || {
            let edge = edge.take().expect("the edge was made");
            halted = Some(HaltedMac::halt(access, clocks, edge, log.time()));
        }));
        steps.extend(writes_of(log, || {
            let halted = halted.take().expect("the MAC was halted");
            let ResetMac { .. } = radio.reset_halted_wifi_mac(halted, PhyChannelWidth::Mhz20);
        }));
        (steps, log.memories())
    });
    let whole = over(READY, u32::MAX, |log, parts| {
        let MacParts {
            mut radio,
            access,
            clocks,
            mut walker,
            mut bank,
            mut power,
        } = parts;
        let bank: Unmasked<'_, _> = Masked::take(&mut bank).publish(MAC_STATION_INTERRUPT_MASK);
        let run = up(access, clocks, &mut power);
        // The words again as the other journal's stop finds them.
        let from = log.accesses().len();
        let bank = bank.mask();
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let (halted, _power) = run.halt(&bank, edge, log.time());
        let ResetMac { .. } = radio.reset_halted_wifi_mac(halted, PhyChannelWidth::Mhz20);
        (writes(log, from), log.memories())
    });
    let places = |steps: &[Access]| -> Vec<_> {
        steps
            .iter()
            .map(|step| (step.region, step.offset))
            .collect()
    };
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
        let MacParts {
            access,
            clocks,
            mut power,
            ..
        } = parts;
        let idle = TxQueues::for_host_model();
        let mut run = up(access, clocks, &mut power);
        for _ in 0..2 {
            let Run::Up(up) = run.now() else {
                panic!("the MAC runs")
            };
            let _quiet = up
                .quiet(NothingOut::from(&idle), log.time())
                .expect("the MAC goes idle");
            let Run::Quiet(quiet) = run.now() else {
                panic!("the MAC is quiet")
            };
            let _up = quiet.resume();
        }
        assert!(matches!(run.now(), Run::Up(_)));
    });
}

/// A MAC that does not go idle leaves a run that offers nothing, and its halt
/// goes as a healthy one's.
#[test]
fn a_busy_mac_leaves_a_run_that_only_halts() {
    over(BusyFor::Ever, 0, |log, parts| {
        let MacParts {
            mut radio,
            access,
            clocks,
            mut walker,
            mut bank,
            mut power,
        } = parts;
        let idle = TxQueues::for_host_model();
        let bank = Masked::take(&mut bank);
        let mut run = up(access, clocks, &mut power);
        let Run::Up(up) = run.now() else {
            panic!("the MAC runs")
        };
        assert!(up.quiet(NothingOut::from(&idle), log.time()).is_err());
        assert!(matches!(run.now(), Run::Out));
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let (halted, _power) = run.halt(&bank, edge, log.time());
        let ResetMac { .. } = radio.reset_halted_wifi_mac(halted, PhyChannelWidth::Mhz20);
    });
}

/// A run opens the power bank masked first, then without what an earlier one
/// latched, then with its own event: an old cause is not taken for a new one.
#[test]
fn a_run_opens_the_power_bank_without_what_was_latched() {
    over(READY, 0, |log, parts| {
        let MacParts { mut power, .. } = parts;
        let mut steps = writes_of(log, || power.mask_all_power_interrupts());
        steps.extend(writes_of(log, || power.clear_all_power_interrupts()));
        steps.extend(writes_of(log, || power.enable_station_tbtt_interrupt()));
        let from = log.accesses().len();
        let open = Masked::take(&mut power).publish(PowerEvents::StationTbtt);
        assert_eq!(writes(log, from), steps);
        drop(open);
    });
}

/// A run let go masks the power bank: nothing of it is enabled.
#[test]
fn a_run_let_go_masks_the_power_bank() {
    over(READY, 0, |log, parts| {
        let MacParts {
            access,
            clocks,
            mut power,
            ..
        } = parts;
        let masked = writes_of(log, || power.mask_all_power_interrupts());
        let run = up(access, clocks, &mut power);
        let let_go = writes_of(log, || drop(run));
        assert_eq!(let_go, masked);
    });
}
