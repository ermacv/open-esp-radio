//! Wi-Fi's level over a journal: its order up and down, its end on every way
//! out, and a second life as the first.

use super::{LendsRadio, WifiOff, WifiOn};
use crate::over_journal::running;
use crate::over_journal::{ClocksAndPhy, clocks_and_phy};
use crate::over_journal::{MacParts, wifi_off, with_mac_parts};
use core::future::Future as _;
use core::task::{Context, Poll, Waker};
use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_ip_espressif_wifi_mac_block::Mac;
use oer_ip_espressif_wifi_mac_block::{receive::WalkerEdge, registers::resets};
use oer_portable_machine_mmio::ResetLine;
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::{Access, Direction, JournalLog, Unmarked, compare_runs, offset};
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{RadioClocks, WifiBusHeld};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{hooked::with_phy_module, registers::PhyModule};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::radio::{
    AtTheMac, RegModemClkEn, Reset, mac_reset_line, modem_bus_gate,
};
use oer_soc_espressif_esp32s31_testing_models::regions;

type Log = JournalLog<FromFacts, Unmarked>;
type Below<'l> = ClocksAndPhy<JournalPlaces<'l, FromFacts, Unmarked>>;
type Off<'l> = WifiOff<JournalPlaces<'l, FromFacts, Unmarked>>;

const WIDTH: PhyChannelWidth = PhyChannelWidth::Mhz20;

/// `body` over what Wi-Fi's level stands on and Wi-Fi, off, both over `log`'s memories.
fn over<T>(log: &mut Log, body: impl for<'l> FnOnce(&'l Log, Below<'l>, Off<'l>) -> T) -> T {
    let log = &*log;
    // The level opens what it reaches.
    log.begins_at_the_reset();
    let wifi = wifi_off(log);
    body(log, clocks_and_phy(log), wifi)
}

/// Wi-Fi's level over the PHY's module, as the session's is over the PHY's guard.
struct OnModule<'m, 'a, 'l>(&'m mut PhyModule<'a, JournalPlaces<'l, FromFacts, Unmarked>>);

impl<'l> LendsRadio for OnModule<'_, '_, 'l> {
    type Placement = JournalPlaces<'l, FromFacts, Unmarked>;
    fn clocks(&mut self) -> &mut RadioClocks<Self::Placement> {
        self.0.clocks()
    }
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld) {
        self.0.write_back_in_the_mac(width, wifi);
    }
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

/// Clocks, then power; the body; the power, then the clocks: the same accesses
/// as those made one by one.
#[test]
fn the_level_is_clocks_then_power_and_back() {
    let parted = compare_runs(
        || FromFacts,
        |log| {
            over(log, |_, mut below, wifi| {
                let (_wifi, ()) = at_once(wifi.on(&mut below, async |on, mac| {
                    (on.first_reset(mac, WIDTH).into(), ())
                }));
            });
        },
        |log| {
            over(log, |_, mut below, mut wifi| {
                let held = below.clocks.switch_wifi_on();
                // Its bank, the last of the way up.
                wifi.mac
                    .power_interrupts
                    .opened(&())
                    .mask_all_power_interrupts();
                pulse(&below.clocks.mac_reset(held.bus()));
                below.phy.write_back_in_the_mac(WIDTH, held.bus());
                below.clocks.switch_wifi_off(&held);
            });
        },
    );
    assert_eq!(parted, None);
}

/// A life let go in its middle ends as one whose body ended there.
#[test]
fn a_life_let_go_takes_the_level_down() {
    let parted = compare_runs(
        || FromFacts,
        |log| {
            over(log, |log, mut below, wifi| {
                let up = {
                    let mut life = core::pin::pin!(wifi.on(&mut below, async |_, mac| {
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
            over(log, |_, mut below, wifi| {
                let _off = at_once(wifi.on(&mut below, async |_, mac| (mac.into(), ())));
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
    let mut below = clocks_and_phy(log);
    for _ in 0..2 {
        assert_ne!(enable(log), 0, "a cause stands open");
        (wifi, ()) = at_once(wifi.on(&mut below, async |_, mut mac| {
            assert_eq!(enable(log), 0);
            mac.power_interrupts
                .opened(&())
                .enable_station_tbtt_interrupt();
            (mac.into(), ())
        }));
    }
}

/// The second life writes what the first did, and nothing of Wi-Fi is on
/// after either.
#[test]
fn a_second_life_is_as_the_first() {
    let mut log = Log::new(FromFacts);
    over(&mut log, |log, mut below, mut wifi| {
        let mut ends = [0; 2];
        for end in &mut ends {
            (wifi, ()) = at_once(wifi.on(&mut below, async |_on, mac| {
                assert!(is_open(&log.accesses()));
                (mac.into(), ())
            }));
            assert!(!is_open(&log.accesses()));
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
        let gate = access.by(modem_bus_gate);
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
            (wifi, ()) = at_once(wifi.on(&mut OnModule(&mut module), async |on, mac| {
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
    Mac::<AtTheMac<'_, Log>>::hooked(&log).erase_key_table();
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
    with_mac_parts(
        log,
        |parts: MacParts<'_, JournalLog<FromFacts, Unmarked>>| {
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
        },
    );
}

/// The first reset has no key to erase.
#[test]
fn a_first_reset_writes_no_word_of_a_key() {
    let mut log = Log::new(FromFacts);
    over(&mut log, |log, mut below, wifi| {
        let _off = at_once(wifi.on(&mut below, async |on, mac| {
            (on.first_reset(mac, WIDTH).into(), ())
        }));
        let erasure = erasure(0);
        assert!(!writes(log).iter().any(|write| is_of(&erasure, write)));
    });
}

/// The pulse is the first two writes, one word held and let go; what the PHY keeps in the block
/// follows it, and nothing goes before it.
#[test]
fn the_mac_block_reset_pulses_before_it_writes_back() {
    let log = Log::new(FromFacts);
    let log = &log;
    let mut below = clocks_and_phy(log);
    let pulsed =
        WifiOn::opened(&mut below, &()).pulse(PhyChannelWidth::Mhz40SecondaryBelow, |line| {
            assert!(log.accesses().is_empty());
            pulse(line);
            log.accesses().len()
        });
    let made = log.accesses();
    let is_write =
        |access: &&oer_portable_machine_model::Access| access.direction == Direction::Write;
    let (pulse, back) = made.split_at(pulsed);
    let resets: std::vec::Vec<_> = pulse
        .iter()
        .filter(is_write)
        .map(|write| write.by(mac_reset_line))
        .collect();
    assert_eq!(resets, [Some(Reset::Asserted), Some(Reset::Released)]);
    assert!(
        back.iter().any(|access| is_write(&access)),
        "the PHY's words are written back"
    );
}

mod start;
mod stop;
