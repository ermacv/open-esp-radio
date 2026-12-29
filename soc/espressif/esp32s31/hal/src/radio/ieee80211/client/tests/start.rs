//! The MAC's start whole, from its reset to its reception, over the registers:
//! every access of the preparation, of the core's opening, of the ring's cold
//! publication, of the walker's start and of the MAC's release, against the same
//! operations made one after another with literal values. What each operation
//! writes is its own tests' to hold; that it is made, when, and with what, is
//! held here.
//!
//! The fences are among the accesses; the journal holds no word of the
//! descriptors.

use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::{MacAddress, RxUnitsPerInterrupt};
use oer_soc_espressif_esp32s31_testing_models::regions;
use std::boxed::Box;
use std::vec::Vec;

use oer_ip_espressif_wifi_mac_block::{
    Addresses, AtReset, Beside, ColdPriorities, DelaySlot, Look, Mac, Pti, TxPowerIndex,
    TxPowerPair, TxPowerTable,
    receive::{RxRingParts, RxTable},
    registers::{RxDma, rx_control::WalkerEnable, rx_descriptor_base},
};
use oer_ip_espressif_wifi_mac_model::edge::MacReadyEdge;
use oer_portable_machine_mmio::{Fence, Placement, Reaches};
use oer_portable_machine_model::{JournalLog, Unmarked, compare_runs};
use oer_portable_memory_dma::DmaRef;
use oer_portable_memory_dma::arena::{Arena, ArenaPlace, Brand, Handle};
use oer_portable_memory_dma::placed::SharedPlaced;
use oer_portable_memory_placement::OfOneTest;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use crate::layouts::DmaWindow;
use crate::radio::ieee80211::client::ResetMac;
use crate::radio::ieee80211::init::{MacColdStartConfig, MacDelayEntropy, Started};
use crate::radio::ieee80211::registers::journal::{MacParts, with_mac_parts};
use oer_portable_values_counter::Hertz;

use crate::radio::ieee80211::registers::{RadioAccess, WithMac};
use crate::radio::places::RadioPlaces;
use oer_ip_espressif_modem_pwr_block::SlowClockPeriod;
use oer_ip_espressif_wifi_bb_block::registers::dictionaries::LowRate;

const SIZE: usize = 128;
const RING: usize = 4;
const BYTES: usize = 8 * SIZE;
/// The longest unit the ring is sized for: every descriptor but the tail and the one held.
const LONGEST: usize = (RING - 2) * SIZE;
/// The table's model address, apart from the arena's.
const TABLE_BASE: u32 = oer_portable_memory_dma::placed::host_base::<DmaWindow>() + 0x1_0000;

/// Every word as written, and the MAC ready at its first question.
type Answer = MacReadyEdge<FromFacts>;
type Log = JournalLog<Answer, Unmarked>;

struct Sources;

impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        // Eleven slots: the third.
        14
    }
}

fn slow_clock() -> SlowClockPeriod {
    SlowClockPeriod::of(Hertz::constant::<150_380>()).expect("a period")
}

/// The power of entry `entry`: another pair for each.
fn pair(entry: usize) -> TxPowerPair {
    let primary = i8::try_from(entry).expect("the table is short") + 1;
    TxPowerPair {
        primary: TxPowerIndex::new(primary),
        alternate: TxPowerIndex::new(primary + 64),
    }
}

fn powers() -> TxPowerTable {
    TxPowerTable::new(core::array::from_fn(pair))
}

const STATION: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 2];

/// `run` over a MAC at its reset, every word `fill`.
fn over(log: &mut Log, fill: u32, run: impl for<'l> FnOnce(MacParts<'l, Answer, Unmarked>)) {
    log.fill(fill);
    with_mac_parts(&*log, run);
}

/// The product's start, its ring of the brand `B`.
fn product<B: Brand<Window = DmaWindow, Place = ArenaPlace<B, BYTES>, Right: OfOneTest>>(
    parts: MacParts<'_, Answer, Unmarked>,
) {
    let MacParts {
        access, mut walker, ..
    } = parts;
    let config = MacColdStartConfig {
        addresses: Addresses {
            station: MacAddress::new(STATION),
            access_point: MacAddress::new(ACCESS_POINT),
        },
        slow_clock: slow_clock(),
    };
    let starting = ResetMac::for_journal(access).begin_cold_start(&mut walker);
    let Started::Ready(ready) = starting.look() else {
        panic!("the edge is there");
    };
    let prepared = ready.configure(
        &mut walker,
        &mut Sources,
        config,
        RxUnitsPerInterrupt::Eight,
    );
    let mut open = prepared.open(&powers());
    let (arena, fresh) = Arena::<B, BYTES>::claim(B::Right::right());
    let mut fresh: Vec<_> = fresh.into_iter().collect();
    fresh.truncate(RING);
    let ring: [Handle<B>; RING] = fresh.try_into().ok().expect("the ring's buffers");
    let table = Box::leak(Box::new(bytemuck::Zeroable::zeroed()));
    let parts = RxRingParts {
        table: RxTable::new(SharedPlaced::host(table, TABLE_BASE)),
        walker,
        arena,
        ring,
    };
    let mut place = MaybeUninit::uninit();
    let (mut ring, start) = open.publish_ring::<LONGEST, _, _, _, _>(&mut place, parts);
    let enabled = ring.enable_walker(start);
    open.start_receive(&enabled);
}

/// The walker's enable, written by the generated accessor.
fn walker_enable<P: Placement>(walker: &mut RxDma<P>, enable: WalkerEnable) {
    walker.modify_rx_control(|w| {
        w.set_walker_enable(enable);
    });
}

/// `mac_rxbuf_init`: its four words, the first two the image's DMA memory
/// ([`DMA_MEMORY`](crate::radio::ieee80211::registers::journal::DMA_MEMORY)), a fence, and the whole BASE, a fence behind it.
fn walker_published<P: Reaches<DmaWindow>>(walker: &mut RxDma<P>) {
    walker.modify_rx_descriptor_upper_limit(|w| {
        w.set_offset(U32::constant::<0x1_f2ff>());
    });
    walker.modify_rx_descriptor_lower_limit(|w| {
        w.set_offset(U32::constant::<0x5100>());
    });
    walker.modify_rx_descriptor_high_window::<DmaWindow>(|w| {
        w.set_address_high_prefix();
    });
    walker.modify_word_007c_opaque(|w| {
        w.set_rx_control_buffer_offset(0);
    });
    walker.order(Fence::All);
    walker.store_rx_descriptor_base::<DmaWindow>(rx_descriptor_base::Whole {
        address: DmaRef::model(TABLE_BASE),
    });
    walker.order(Fence::All);
}

/// What the configuration asks beside the MAC, each answer written out.
struct Written<'c, M: RadioPlaces>(&'c mut RadioAccess<M, ()>);

/// A priority, written out.
const fn pti<const NUMBER: u32>() -> Pti {
    Pti::from_bits(U32::constant::<NUMBER>())
}

impl<M: RadioPlaces> Beside<M::WifiMac> for Written<'_, M> {
    /// Events 1, 3, 10 and 15 have 5, 7, 3 and 1.
    ///
    /// SOURCE: `BLOB_LIBCOEX_PTI_TABLE`.
    const PRIORITIES: ColdPriorities = ColdPriorities {
        receive_ack: pti::<7>(),
        default: pti::<1>(),
        trigger_based: [
            pti::<5>(),
            pti::<7>(),
            pti::<7>(),
            pti::<7>(),
            pti::<5>(),
            pti::<5>(),
            pti::<5>(),
        ],
        beamforming: [pti::<5>(), pti::<7>(), pti::<7>()],
        multi_target: [pti::<3>(), pti::<3>()],
    };

    fn delay(&mut self) -> DelaySlot {
        DelaySlot::from_random(3)
    }
    fn low_rate_off(&mut self, mac: &Mac<M::WifiMac>) {
        self.0
            .baseband_rx
            .opened(WithMac::of(mac))
            .set_low_rate(LowRate::Disabled);
    }
    fn follow_slow_clock(&mut self, mac: &Mac<M::WifiMac>) {
        self.0
            .power
            .opened(WithMac::of(mac))
            .start_timer_update_by_slow_clock(slow_clock());
    }
}

/// The same, by the unit's own states with what lies beside them, then operation by operation. What
/// the configuration writes, and in which order, is the unit's test
/// (`a_configuration_makes_each_operation_once_in_its_order`).
///
/// SOURCE: `BLOB_LIBPP_MAC_CHANNEL_SWITCH` for the release; the core's opening and the walker's first
/// clear are ours.
fn one_by_one(parts: MacParts<'_, Answer, Unmarked>) {
    let MacParts {
        access, mut walker, ..
    } = parts;
    let (mac, mut beside) = access.part();
    let mac = AtReset::of_modelled(mac.into_modelled());
    let Look::Ready(ready) = mac.start(&mut walker).look() else {
        panic!("the edge is there");
    };
    let mac = ready.configure(
        &mut walker,
        &mut Written(&mut beside),
        Addresses {
            station: MacAddress::new(STATION),
            access_point: MacAddress::new(ACCESS_POINT),
        },
        RxUnitsPerInterrupt::Eight,
    );
    let mut registers = beside.with(mac.open(&powers()));
    let mut walker = walker.into_modelled();
    // The ring's cold publication: BASE is its first descriptor, written once
    // the descriptors are in memory.
    walker_published(&mut walker);
    // The walker's start, then the MAC's release.
    walker.order(Fence::All);
    walker_enable(&mut walker, WalkerEnable::Enabled);
    walker.order(Fence::All);
    registers.mac.release_stop_without_power_save();
    registers
        .power
        .opened(&())
        .select_wifi_no_power_save_regdma_link();
    // The product's MAC is let go with its run here: its timers are stopped.
    registers.power.opened(&()).stop_station_tbtt();
    registers.power.opened(&()).stop_station_tsf();
    registers.power.opened(&()).stop_softap_tsf();
}

/// The tests' own placement: a static of the test's image, never published.
macro_rules! test_static {
    (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
        static $name: oer_portable_memory_dma::placed::DmaStatic<$right, $ty> =
            // SAFETY: the test publishes no address of it to any hardware.
            unsafe { oer_portable_memory_dma::placed::DmaStatic::placed() };
    };
}

/// One run a brand: a brand's place is claimed once.
macro_rules! brand {
    ($name:ident) => {
        #[expect(unsafe_code, reason = "the tests' placement")]
        mod $name {
            oer_portable_memory_placement::own_series! { pub(crate) Series; }
            oer_portable_memory_dma::arena! {
                pub(crate) Rx: window crate::layouts::DmaWindow, count 8, size 128, floor 56,
                    placed by test_static in ".dma.bss.receive_test",
                        for oer_portable_memory_placement::Own<Series>;
            }
        }
    };
}

brand!(over_zeros);
brand!(over_ones);

#[test]
fn the_start_makes_each_operation_once_in_its_order() {
    let answers = || MacReadyEdge::new(regions::wifi_mac::REGION, FromFacts);
    let from_zeros = compare_runs(
        answers,
        |log| over(log, 0, product::<over_zeros::Rx>),
        |log| over(log, 0, one_by_one),
    );
    assert_eq!(from_zeros, None);
    let from_ones = compare_runs(
        answers,
        |log| over(log, u32::MAX, product::<over_ones::Rx>),
        |log| over(log, u32::MAX, one_by_one),
    );
    assert_eq!(from_ones, None);
}
