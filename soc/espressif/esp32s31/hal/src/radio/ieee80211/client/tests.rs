//! Wi-Fi's level over a journal: its order up and down, its end on every way
//! out, and a second life as the first.

use super::{HaltedMac, LendsRadio as _, OpenMac, WifiOff, WifiOn};
use crate::radio::ieee80211::dma::receive::WalkerEdge;
use crate::radio::ieee80211::registers::journal::{MacParts, wifi_off, with_mac_parts, words};
use crate::radio::phy::frequency::PhyChannelWidth;
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories, with_domain};
use crate::system::root::RadioHardware;
use core::future::Future as _;
use core::task::{Context, Poll, Waker};
use oer_portable_machine_model::{
    Access, AsWritten, Direction, JournalLog, Unmarked, compare_runs,
};

type Log = JournalLog<AsWritten, Unmarked>;
type Domain<'l> = crate::radio::domain::RadioDomain<JournalPlacement<'l, AsWritten, Unmarked>>;
type Off<'l> = WifiOff<JournalPlacement<'l, AsWritten, Unmarked>>;

const WIDTH: PhyChannelWidth = PhyChannelWidth::Mhz20;

/// `body` over the domain and Wi-Fi, off, both over `log`'s memories.
fn over(log: &mut Log, body: impl for<'l> FnOnce(&'l Log, Domain<'l>, Off<'l>)) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let wifi = wifi_off(log, memories).expect("each memory holds its block's window");
    with_domain(log, memories, |domain| body(log, domain, wifi))
        .expect("each memory holds its block's window");
}

/// The answer of a future that waits for nothing.
fn at_once<T>(future: impl Future<Output = T>) -> T {
    let mut future = core::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(answer) => answer,
        Poll::Pending => panic!("the future waits"),
    }
}

/// A wait of one poll.
async fn one_wait() {
    let mut waited = false;
    core::future::poll_fn(|_| {
        if waited {
            Poll::Ready(())
        } else {
            waited = true;
            Poll::Pending
        }
    })
    .await;
}

fn writes(log: &Log) -> std::vec::Vec<Access> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .collect()
}

/// The partition round-trips through the level's owner without MMIO.
#[test]
fn wifi_off_returns_its_partition() {
    let (_radio, partitions) =
        RadioHardware::for_host_test().split(crate::system::root::host_place());
    let (off, rx_dma) = WifiOff::from_partition(partitions.wifi);
    let _partition = off.into_partition(rx_dma);
}

/// Power, then clocks; the body; the clocks, then the power: the same accesses
/// as those made one by one.
#[test]
fn the_level_is_power_then_clocks_and_back() {
    let parted = compare_runs(
        || AsWritten,
        |log| {
            over(log, |_, mut domain, wifi| {
                let (_wifi, ()) = at_once(wifi.on(&mut domain, async |on, mac| {
                    (on.first_reset(mac, WIDTH).into(), ())
                }));
            });
        },
        |log| {
            over(log, |_, mut domain, _| {
                domain.power_up_wifi();
                domain.enable_wifi_clocks();
                domain.reset_wifi_mac_block(WIDTH);
                domain.release_wifi_clocks();
                domain.power_down_wifi();
            });
        },
    );
    assert_eq!(parted, None);
}

/// Wi-Fi's power-down takes back all its power-up wrote, the low-power clock's
/// selection among it: every word of the two holds at the end what it held.
#[test]
fn the_power_down_leaves_every_word_as_the_power_up_found_it() {
    let mut log = Log::new(AsWritten);
    over(&mut log, |log, mut domain, _| {
        domain.power_up_wifi();
        let selected = writes(log).len();
        domain.power_down_wifi();
        assert!(writes(log).len() > selected);
        let made = log.accesses();
        for word in &made {
            let same =
                |access: &&Access| (access.region, access.offset) == (word.region, word.offset);
            // Nothing is written unread, so the first access found the word.
            let found = made.iter().find(same);
            let left = made.iter().rfind(same);
            assert_eq!(
                found.map(|access| (access.direction, access.value)),
                left.map(|access| (Direction::Read, access.value)),
                "{word:?}"
            );
        }
    });
}

/// A life let go in its middle ends as one whose body ended there.
#[test]
fn a_life_let_go_takes_the_level_down() {
    let parted = compare_runs(
        || AsWritten,
        |log| {
            over(log, |log, mut domain, wifi| {
                let up = {
                    let mut life = core::pin::pin!(wifi.on(&mut domain, async |_, mac| {
                        one_wait().await;
                        (mac.into(), ())
                    }));
                    let polled = life.as_mut().poll(&mut Context::from_waker(Waker::noop()));
                    assert!(polled.is_pending());
                    log.accesses().len()
                };
                assert!(log.accesses().len() > up, "its end writes");
            });
        },
        |log| {
            over(log, |_, mut domain, wifi| {
                let _ = at_once(wifi.on(&mut domain, async |_, mac| (mac.into(), ())));
            });
        },
    );
    assert_eq!(parted, None);
}

/// The second life writes what the first did, and nothing of Wi-Fi is on
/// after either.
#[test]
fn a_second_life_is_as_the_first() {
    let mut log = Log::new(AsWritten);
    over(&mut log, |log, mut domain, mut wifi| {
        let mut ends = [0; 2];
        for end in &mut ends {
            (wifi, ()) = at_once(wifi.on(&mut domain, async |on, mac| {
                assert!(
                    on.over()
                        .radio()
                        .module_held(crate::power::clock::ModemClockModule::Wifi)
                );
                (mac.into(), ())
            }));
            assert!(!domain.module_held(crate::power::clock::ModemClockModule::Wifi));
            *end = writes(log).len();
        }
        let [first, second] = ends;
        let made = writes(log);
        assert!(
            made[..first] == made[first..second],
            "the second life writes otherwise"
        );
        assert_ne!(first, 0);
    });
}

/// The words of the key table `writes` holds, in their order, with what was
/// written.
fn key_words(writes: &[Access]) -> std::vec::Vec<(u32, u32)> {
    let first = words::KEY_TABLE.get();
    writes
        .iter()
        .filter(|access| access.region == words::REGION && access.offset.get() >= first)
        .map(|access| ((access.offset.get() - first) / 4, access.value))
        .filter(|(word, _)| (*word as usize) < words::KEY_TABLE_WORDS)
        .collect()
}

/// A stop erases every key's words, last, once the block's reset has made its
/// entry invalid.
#[test]
fn a_stop_s_reset_ends_with_the_keys_erased() {
    let mut log = Log::new(AsWritten);
    // Every bit a field names: an entry's control word keeps the two others.
    let memories = RadioMemories::new(&mut log, 0xcfff_ffff);
    let log = &log;
    with_mac_parts(log, memories, |parts: MacParts<'_, AsWritten, Unmarked>| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = HaltedMac::halt(OpenMac::for_journal(access), edge, log.time());
        let from = writes(log).len();
        let _mac = WifiOn::for_journal(&mut radio).reset_halted(halted, WIDTH);
        let made = writes(log).split_off(from);
        let erased: std::vec::Vec<_> = (0..words::KEY_TABLE_WORDS as u32)
            .map(|word| (word, 0))
            .collect();
        assert_eq!(key_words(&made), erased);
        let last = made.split_at(made.len() - erased.len()).1;
        assert_eq!(key_words(last), erased, "nothing is written after them");
    })
    .expect("each memory holds its block's window");
}

/// The first reset has no key to erase.
#[test]
fn a_first_reset_writes_no_word_of_a_key() {
    let mut log = Log::new(AsWritten);
    over(&mut log, |log, mut domain, wifi| {
        let _ = at_once(wifi.on(&mut domain, async |on, mac| {
            (on.first_reset(mac, WIDTH).into(), ())
        }));
        assert_eq!(key_words(&writes(log)), []);
    });
}
