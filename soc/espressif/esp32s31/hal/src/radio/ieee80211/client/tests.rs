//! Wi-Fi's level over a journal: its order up and down, its end on every way
//! out, and a second life as the first.

use super::{LendsRadio as _, WifiOff};
use crate::radio::ieee80211::registers::journal::wifi_off;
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
                let _reset = domain.reset_wifi_mac_block(WIDTH);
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
