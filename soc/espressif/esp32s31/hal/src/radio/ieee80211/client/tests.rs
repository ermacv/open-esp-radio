//! Wi-Fi's level over a journal: its order up and down, its end on every way
//! out, and a second life as the first.

use super::{LendsRadio as _, WifiOff, WifiOn};
use crate::radio::domain::WifiBusHeld;
use crate::radio::over_journal::running;
use crate::radio::over_journal::{MacParts, wifi_off, with_mac_parts};
use crate::radio::over_journal::{with_domain, with_phy_module};
use crate::radio::partitions::RadioHardware;
use crate::radio::phy::PhyChannelWidth;
use core::future::Future as _;
use core::task::{Context, Poll, Waker};
use oer_ip_espressif_wifi_mac_block::Mac;
use oer_ip_espressif_wifi_mac_block::{receive::WalkerEdge, registers::resets};
use oer_portable_machine_mmio::{Block, ResetLine, hook::Hooked};
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{
    Access, Direction, JournalLog, Probe, Unmarked, compare_runs, offset,
};
use oer_soc_espressif_esp32s31_pac::{
    hp_sys_clkrst::{HpSysClkrstRadio, modem_ctrl0::RegModemClkEn},
    instances,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;

type Log = JournalLog<FromFacts, Unmarked>;
type Domain<'l> = crate::radio::domain::RadioDomain<JournalPlaces<'l, FromFacts, Unmarked>>;
type Off<'l> = WifiOff<JournalPlaces<'l, FromFacts, Unmarked>>;

const WIDTH: PhyChannelWidth = PhyChannelWidth::Mhz20;

/// `body` over the domain and Wi-Fi, off, both over `log`'s memories.
fn over<T>(log: &mut Log, body: impl for<'l> FnOnce(&'l Log, Domain<'l>, Off<'l>) -> T) -> T {
    let log = &*log;
    // The level opens what it reaches.
    log.begins_at_the_reset();
    let wifi = wifi_off(log);
    with_domain(log, |domain| body(log, domain, wifi))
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

/// The line held and let go.
fn pulse<L: ResetLine<resets::Mac>>(line: &L) {
    line.assert();
    line.release();
}

/// The partition round-trips through the level's owner without MMIO.
#[test]
fn wifi_off_returns_its_partition() {
    let log = Log::marked(FromFacts);
    let mut place = core::mem::MaybeUninit::uninit();
    let (_radio, partitions) =
        RadioHardware::compose(crate::radio::over_journal::parts(&log), 0..0)
            .split(&mut place, crate::radio::over_journal::reference(&log));
    let (off, rx_dma) = WifiOff::from_partition(partitions.wifi);
    let _partition = off.into_partition(rx_dma);
}

/// Clocks, then power; the body; the power, then the clocks: the same accesses
/// as those made one by one.
#[test]
fn the_level_is_clocks_then_power_and_back() {
    let parted = compare_runs(
        || FromFacts,
        |log| {
            over(log, |_, mut domain, wifi| {
                let (_wifi, ()) = at_once(wifi.on(&mut domain, async |on, mac| {
                    (on.first_reset(mac, WIDTH).into(), ())
                }));
            });
        },
        |log| {
            over(log, |_, mut domain, mut wifi| {
                let _powered = domain.hold_wifi().power_up();
                // Its bank, the last of the way up.
                wifi.mac
                    .power_interrupts
                    .opened(&())
                    .mask_all_power_interrupts();
                domain.reset_wifi_mac_block(WIDTH, &WifiBusHeld::by_a_module(), |line| pulse(line));
                let mut clocked = domain.wifi_held();
                clocked.power_down();
                clocked.release();
            });
        },
    );
    assert_eq!(parted, None);
}

/// Wi-Fi's power-down takes back all its power-up wrote, the low-power clock's
/// selection among it: every word of the two holds at the end what it held.
#[test]
fn the_power_down_leaves_every_word_as_the_power_up_found_it() {
    let mut log = Log::new(FromFacts);
    over(&mut log, |log, mut domain, _| {
        let clocked = domain.hold_wifi();
        let from = log.accesses().len();
        let _powered = clocked.power_up();
        let selected = writes(log).len();
        domain.wifi_held().power_down();
        assert!(writes(log).len() > selected);
        let made = log.accesses().split_off(from);
        for word in &made {
            let same = |access: &&Access| access.place() == word.place();
            // Nothing is written unread, so the first access found the word.
            let (Some(found), Some(left)) = (made.iter().find(same), made.iter().rfind(same))
            else {
                panic!("the word itself is among them");
            };
            assert_eq!(found.direction, Direction::Read, "{word:?}");
            assert!(found.has_the_word_of(left), "{found:?} {left:?}");
        }
    });
}

/// A life let go in its middle ends as one whose body ended there.
#[test]
fn a_life_let_go_takes_the_level_down() {
    let parted = compare_runs(
        || FromFacts,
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
                let _off = at_once(wifi.on(&mut domain, async |_, mac| (mac.into(), ())));
            });
        },
    );
    assert_eq!(parted, None);
}

/// The WDEVPWR bank lies outside the reset of the MAC's block. Whoever left a cause open, an earlier
/// program or the life before, a coming up closes it, and behind the bus and the gate that it needs.
#[test]
fn each_coming_up_closes_the_power_bank() {
    let enable = |log: &Log| {
        let offset = offset!(oer_ip_espressif_modem_pwr_block::registers::enable::OFFSET);
        log.word(regions::modem_pwr::REGION, offset)
            .expect("the block's word")
    };
    let log = Log::new(FromFacts);
    // Every cause open, as a chip's word may be found.
    log.fill(u32::MAX);
    let log = &log;
    let mut wifi = wifi_off(log);
    with_domain(log, |mut domain| {
        for _ in 0..2 {
            assert_ne!(enable(log), 0, "a cause stands open");
            (wifi, ()) = at_once(wifi.on(&mut domain, async |_, mut mac| {
                assert_eq!(enable(log), 0);
                mac.power_interrupts
                    .opened(&())
                    .enable_station_tbtt_interrupt();
                (mac.into(), ())
            }));
        }
    });
}

/// The second life writes what the first did, and nothing of Wi-Fi is on
/// after either.
#[test]
fn a_second_life_is_as_the_first() {
    let mut log = Log::new(FromFacts);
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

/// Whether the modem's register bus is open behind `made`.
fn is_open(made: &[Access]) -> bool {
    let gate = made.iter().rev().find_map(|access| {
        let gate = access.by(|at| {
            HpSysClkrstRadio::<Hooked<'_, Probe, instances::HpSysClkrst>>::new(Block::hooked(at))
                .read_modem_ctrl0()
                .reg_modem_clk_en()
        });
        gate.filter(|_| access.direction == Direction::Write)
    });
    gate == Some(RegModemClkEn::Enabled)
}

/// A second start with RF closed. Between the two the PHY let its module go, so nothing holds the
/// modem and its register bus is closed. Every access of either start and either stop to the modem's
/// own registers finds the bus open: a write into a closed bus is lost.
#[test]
fn a_start_with_rf_closed_writes_into_an_open_bus() {
    let log = Log::new(FromFacts);
    let log = &log;
    let mut wifi = wifi_off(log);
    with_phy_module(log, |mut module, _sensor| {
        // The PHY's registration holds its module over the first start.
        let _registered = module.clocked();
        for _ in 0..2 {
            (wifi, ()) = at_once(wifi.on(module.radio(), async |on, mac| {
                (on.first_reset(mac, WIDTH).into(), ())
            }));
            // RF closes behind the stop.
            module.clocked().release();
        }
    });
    let made = log.accesses();
    // Its own clock, the code of the modem's clocks and the slow clock's choice lie before it.
    let before = [
        regions::hp_sys_clkrst::REGION,
        regions::pmu::REGION,
        regions::lp_aon_clkrst::REGION,
    ];
    let behind = made
        .iter()
        .enumerate()
        .filter(|(_, access)| !before.contains(&access.region));
    let mut seen = 0;
    for (at, access) in behind {
        seen += 1;
        assert!(is_open(&made[..at]), "a closed bus: {access:?}");
    }
    assert_ne!(seen, 0);
    assert!(!is_open(&made), "nothing holds it at the end");
}

/// The stores that erase the key table, over words of `fill`.
fn erasure(fill: u32) -> std::vec::Vec<Access> {
    let log = Log::new(FromFacts);
    log.fill(fill);
    Mac::<Hooked<'_, Log, instances::WifiMac>>::hooked(&log).erase_key_table();
    writes(&log)
}

/// Whether `write` goes to a word that `erasure` erases.
fn is_of(erasure: &[Access], write: &Access) -> bool {
    erasure.iter().any(|erased| erased.place() == write.place())
}

/// A stop erases every key's words, last, once the block's reset has made its
/// entry invalid.
#[test]
fn a_stop_s_reset_ends_with_the_keys_erased() {
    let log = Log::new(FromFacts);
    // Every bit a field names: an entry's control word keeps the two others.
    const FILL: u32 = 0xcfff_ffff;
    log.fill(FILL);
    let log = &log;
    with_mac_parts(log, |parts: MacParts<'_, FromFacts, Unmarked>| {
        let MacParts {
            mut radio,
            access,
            mut walker,
            ..
        } = parts;
        let edge = WalkerEdge::of_modelled_ring(&mut walker);
        let halted = running(access).halt(edge, log);
        let from = writes(log).len();
        let _mac = WifiOn::opened(&mut radio, &()).reset_halted(halted, WIDTH);
        let made = writes(log).split_off(from);
        let erasure = erasure(FILL);
        let (before, last) = made.split_at(made.len() - erasure.len());
        assert!(last == erasure, "nothing is written after them");
        assert!(!before.iter().any(|write| is_of(&erasure, write)));
    });
}

/// The first reset has no key to erase.
#[test]
fn a_first_reset_writes_no_word_of_a_key() {
    let mut log = Log::new(FromFacts);
    over(&mut log, |log, mut domain, wifi| {
        let _off = at_once(wifi.on(&mut domain, async |on, mac| {
            (on.first_reset(mac, WIDTH).into(), ())
        }));
        let erasure = erasure(0);
        assert!(!writes(log).iter().any(|write| is_of(&erasure, write)));
    });
}

mod start;
mod stop;
