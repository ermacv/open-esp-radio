//! The MAC's quiet, its release and its halt over the journal of register
//! accesses, the MAC's activity answered by its model.

extern crate std;

use std::vec::Vec;

use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Unmarked, compare_runs};
use oer_portable_time_values::Duration;

use super::{MAC_STOP_HOLD, WifiMacHal};
use crate::radio::ieee80211::client::{HaltedMac, OpenMac, WifiOn};
use crate::radio::ieee80211::dma::receive::WalkerEdge;
use crate::radio::ieee80211::registers::channel::model::{BusyFor, MacActivityModel};
use crate::radio::ieee80211::registers::journal::{MacParts, with_mac, with_mac_parts};
use crate::radio::phy::frequency::PhyChannelWidth;
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};

type Model = MacActivityModel<AsWritten>;
type Log = JournalLog<Model, Unmarked>;
type Hal<'r, 'l> = WifiMacHal<'r, JournalPlacement<'l, Model, Unmarked>>;

fn busy_for(micros: u64) -> Model {
    MacActivityModel::new(BusyFor::Time(Duration::from_micros(micros)), AsWritten)
}

/// `body` over the MAC of a fresh journal, every word `fill`.
fn over<R>(
    log: &mut Log,
    fill: u32,
    body: impl for<'l> FnOnce(&'l Log, &mut Hal<'_, 'l>) -> R,
) -> R {
    let memories = RadioMemories::new(log, fill);
    let log = &*log;
    with_mac(log, memories, |registers| {
        body(log, &mut WifiMacHal::over(registers))
    })
    .expect("each memory holds its block's window")
}

/// A hold of `micros` on the run's time, as an expectation writes one.
fn held(log: &Log, micros: u32) {
    use oer_portable_time_contracts_settle::{Settle, SettleLimit, hold};
    let limit = SettleLimit::new(Duration::from_micros(u64::from(micros)));
    hold(Settle::new(limit.expect("a settle's length"), log));
}

fn writes(log: &Log) -> usize {
    log.accesses()
        .iter()
        .filter(|access| access.direction == Direction::Write)
        .count()
}

/// A quiet writes its request alone, and is over no sooner than the
/// vendor's two waits after it, nor later than its named bound.
#[test]
fn a_quiet_asks_once_and_waits_until_the_mac_is_idle() {
    for (busy, least) in [(0, 25), (12, 25), (20, 25), (30, 35), (39, 44)] {
        let mut log = Log::new(busy_for(busy));
        over(&mut log, 0, |log, mac| {
            assert_eq!(mac.quiet(log), Ok(()), "busy for {busy}");
            assert_eq!(writes(log), 1);
            let passed = log.time().now();
            assert!(passed >= least, "busy for {busy}: over at {passed}");
            // The bound, and the samples that begin the three settles.
            assert!(passed <= 45 + 6, "busy for {busy}: over at {passed}");
        });
    }
}

/// The request the quiet makes is the vendor's whole one, and its release
/// gives the word back.
#[test]
fn a_quiet_and_its_resume_leave_the_control_word_as_it_was() {
    let parted = compare_runs(
        || busy_for(0),
        |log| {
            over(log, 0, |log, mac| {
                mac.quiet(log).expect("the MAC goes idle");
                mac.resume();
            });
            let memories = log.memories();
            assert!(
                memories
                    .iter()
                    .any(|(_, words)| words.iter().any(|word| *word != 0))
            );
        },
        |log| {
            over(log, 0, |log, mac| {
                mac.registers.request_mac_channel_stop_without_power_save();
                held(log, 20);
                // The activity read when the hold ends: a MAC idle then is not
                // asked again.
                let _ = mac.registers.mac_activity();
                // `hal_mac_deinit`'s last wait.
                held(log, 5);
                mac.registers.resume_mac_channel_without_power_save();
                mac.registers.select_wifi_no_power_save_regdma_link();
            });
        },
    );
    assert_eq!(parted, None);
}

/// A MAC that never goes idle is told, with what it read last, in the same
/// bound; the request stands.
#[test]
fn a_mac_that_stays_busy_is_told_within_the_bound() {
    let mut log = Log::new(MacActivityModel::new(BusyFor::Ever, AsWritten));
    over(&mut log, 0, |log, mac| {
        let busy = mac.quiet(log).expect_err("the MAC stays busy");
        assert!(!busy.activity.is_idle());
        assert_ne!(busy.activity.number(), 0);
        assert!(log.time().now() <= 40 + 5);
        assert_eq!(writes(log), 1);
    });
}

/// A halt is the walker's edge, the request and its hold, and the block's
/// reset after them: the same as those made one by one. The activity is not
/// read.
#[test]
fn a_halted_mac_s_block_is_reset_after_the_edge_and_the_request() {
    for busy in [BusyFor::Time(Duration::ZERO), BusyFor::Ever] {
        let make = || MacActivityModel::new(busy, AsWritten);
        let width = PhyChannelWidth::Mhz20;
        let parted = compare_runs(
            make,
            |log| {
                let memories = RadioMemories::new(log, 0);
                let log = &*log;
                with_mac_parts(log, memories, |parts: MacParts<'_, Model, Unmarked>| {
                    let MacParts {
                        mut radio,
                        access,
                        mut walker,
                        ..
                    } = parts;
                    let edge = WalkerEdge::of_modelled_ring(&mut walker);
                    let before = log.time().now();
                    let halted = HaltedMac::halt(OpenMac::for_journal(access), edge, log);
                    assert!(
                        log.time().now() - before >= MAC_STOP_HOLD.micros(),
                        "the request is held"
                    );
                    let _mac = WifiOn::for_journal(&mut radio).reset_halted(halted, width);
                })
                .expect("each memory holds its block's window");
            },
            |log| {
                let memories = RadioMemories::new(log, 0);
                let log = &*log;
                with_mac_parts(log, memories, |parts: MacParts<'_, Model, Unmarked>| {
                    let MacParts {
                        mut radio,
                        mut access,
                        mut walker,
                        ..
                    } = parts;
                    walker.clear_mac_rx_walker_enable();
                    walker.order_device_accesses();
                    access
                        .registers
                        .request_mac_channel_stop_without_power_save();
                    held(log, 20);
                    radio.reset_wifi_mac_block(width);
                    access.registers.erase_mac_key_table();
                })
                .expect("each memory holds its block's window");
            },
        );
        assert_eq!(parted, None, "{busy:?}");
    }
}

/// A chain's start over the journal: the queue's words, a fence, the store of
/// ENABLE and VALID alone, and a fence. Everything the chain's descriptors and
/// the queue's words say is written before the MAC is let at them.
#[test]
fn a_chain_is_published_between_two_fences() {
    use oer_portable_machine_mmio::Fence;
    use oer_portable_machine_model::Entry;

    let mut log = Log::new(busy_for(0));
    let entries = over(&mut log, 0, |log, mac| {
        crate::radio::ieee80211::registers::tx::tests::start_legacy(mac.registers);
        log.entries()
    });
    let fence = |entry: &Entry<Unmarked>| *entry == Entry::Fence(Fence::All);
    let runs: Vec<_> = entries.split(fence).collect();
    let [program, publication, after] = runs.as_slice() else {
        panic!("two fences: {entries:?}");
    };
    assert!(!program.is_empty() && !publication.is_empty() && after.is_empty());
    let words: Vec<_> = publication
        .iter()
        .filter_map(|entry| match entry {
            Entry::Access(access) => Some(access.offset),
            _ => None,
        })
        .collect();
    assert!(words.windows(2).all(|pair| pair.first() == pair.last()));
}

/// The walker's cursor over the journal: LAST, a fence, NEXT, a fence.
#[test]
fn the_cursor_reads_its_two_words_in_order() {
    use crate::radio::ieee80211::registers::rx::walker::{held::Operations, of};
    use oer_portable_machine_mmio::Fence;
    use oer_portable_machine_model::Entry;

    let mut log = Log::new(busy_for(0));
    let memories = RadioMemories::new(&mut log, 0);
    let words = with_mac_parts(&log, memories, |mut parts| {
        let _ = parts.walker.mac_rx_last_descriptor_low();
        let _ = parts.walker.mac_rx_next_descriptor();
        let alone = log.entries();
        let _ = of(&mut parts.walker).cursor();
        (alone, log.entries())
    })
    .expect("each memory holds its block's window");
    let (alone, whole) = words;
    let fence = Entry::Fence(Fence::All);
    let [last, next] = alone.as_slice() else {
        panic!("two reads: {alone:?}");
    };
    assert_eq!(
        whole.get(2..),
        Some([*last, fence, *next, fence].as_slice())
    );
}
