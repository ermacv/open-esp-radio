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
use std::boxed::Box;
use std::vec::Vec;

use oer_ip_espressif_wifi_mac_block::{
    ColdPriorities, ColdStart, DelaySlot, Pti, TxPowerIndex, TxPowerPair, TxPowerTable,
    receive::{RxRingParts, RxTable},
    registers::{RxDma, cold_handshake_control, rx_control::WalkerEnable, rx_descriptor_base},
};
use oer_portable_machine_mmio::{Fence, Placement, Reaches};
use oer_portable_machine_model::{JournalLog, Read, Unmarked, compare_runs};
use oer_portable_memory_dma::DmaRef;
use oer_portable_memory_dma::arena::{Arena, ArenaPlace, Brand, Handle};
use oer_portable_memory_dma::placed::SharedPlaced;
use oer_portable_memory_placement::OfOneTest;
use oer_portable_values_bounded::bits::U32;

use crate::layouts::DmaWindow;
use crate::radio::coex::CoexPti;
use crate::radio::ieee80211::client::ResetMac;
use crate::radio::ieee80211::init::{
    MacCoexEvent, MacCoexPti, MacCoexPtiSource, MacColdStartConfig, MacDelayEntropy,
    MacSlowClockCalibration, MacSlowClockCalibrationSource, Started,
};
use crate::radio::ieee80211::registers::journal::{MacParts, with_mac_parts, words};
use crate::radio::phy::registers::journal::RadioMemories;
use crate::types::{MacInterface, MacRtcCalibration, PhyLowRate};

const SIZE: usize = 128;
const RING: usize = 4;
const BYTES: usize = 8 * SIZE;
/// The longest unit the ring is sized for: every descriptor but the tail and the one held.
const LONGEST: usize = (RING - 2) * SIZE;
/// The table's model address, apart from the arena's.
const TABLE_BASE: u32 = ARENA_BASE + 0x1_0000;
/// Where the host model places the arena.
const ARENA_BASE: u32 = oer_portable_memory_dma::placed::host_base::<DmaWindow>();

type Answer = fn(&Read) -> u32;
type Log = JournalLog<Answer, Unmarked>;

/// Every word as written, and the MAC ready at its first question.
fn ready(read: &Read) -> u32 {
    if read.region == words::REGION && read.offset == words::COLD_HANDSHAKE {
        U32::<1>::constant::<1>().place::<{ cold_handshake_control::READY_START }>(read.written())
    } else {
        read.written()
    }
}

/// A platform whose every answer is another number.
struct Sources;

impl MacCoexPtiSource for Sources {
    fn mac_coex_pti(&mut self, event: MacCoexEvent) -> MacCoexPti {
        let priority = match event {
            MacCoexEvent::Event1 => 1,
            MacCoexEvent::Event3 => 2,
            MacCoexEvent::Event10 => 3,
            MacCoexEvent::Event15 => 4,
        };
        MacCoexPti::from(CoexPti::new(priority).expect("a priority of four bits"))
    }
}
impl MacDelayEntropy for Sources {
    fn mac_delay_random(&mut self) -> u32 {
        // Eleven slots: the third.
        14
    }
}
impl MacSlowClockCalibrationSource for Sources {
    fn mac_slow_clock_calibration(&mut self) -> MacSlowClockCalibration {
        MacSlowClockCalibration::from_osi_value(0x1_2345)
    }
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
    let memories = RadioMemories::new(log, fill);
    with_mac_parts(&*log, memories, run).expect("each memory holds its block's window");
}

/// The product's start, its ring of the brand `B`.
fn product<B: Brand<Window = DmaWindow, Place = ArenaPlace<B, BYTES>, Right: OfOneTest>>(
    parts: MacParts<'_, Answer, Unmarked>,
) {
    let MacParts {
        access, mut walker, ..
    } = parts;
    let config = MacColdStartConfig {
        station_address: STATION,
        access_point_address: ACCESS_POINT,
    };
    let starting = ResetMac::for_journal(access).begin_cold_start(&mut walker);
    let Started::Ready(ready) = starting.look() else {
        panic!("the edge is there");
    };
    let prepared = ready.configure(&mut walker, &mut Sources, config);
    let mut open = prepared.open(&powers());
    let (arena, fresh) = Arena::<B, BYTES>::claim(B::Right::right());
    let mut fresh: Vec<_> = fresh.collect();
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

/// `mac_rxbuf_init`: its four words, the first two the ring's own memory, a fence, and the whole BASE, a fence behind it.
fn walker_published<P: Reaches<DmaWindow>>(walker: &mut RxDma<P>) {
    walker.modify_rx_descriptor_upper_limit(|w| {
        // The table's last descriptor: the arena lies below it.
        w.set_offset(U32::field::<0>(TABLE_BASE + 3 * 12));
    });
    walker.modify_rx_descriptor_lower_limit(|w| {
        w.set_offset(U32::field::<0>(ARENA_BASE));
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

/// The same, operation by operation.
///
/// SOURCE: complete pinned `libpp.a[hal_mac.o]::hal_init` for the preparation's
/// order from the ready edge to the coexistence's priorities, and
/// `BLOB_LIBPP_MAC_CHANNEL_SWITCH` for the release; the core's hold, its opening
/// and the walker's first clear are this HAL's.
fn one_by_one(parts: MacParts<'_, Answer, Unmarked>) {
    let MacParts {
        mut access, walker, ..
    } = parts;
    let mut walker = walker.into_modelled();
    let registers = &mut access.registers;
    walker_enable(&mut walker, WalkerEnable::Disabled);
    walker.order(Fence::All);
    registers.mac.request_cold_start();
    assert_eq!(registers.mac.cold_start(), ColdStart::Ready);
    registers.mac.hold();
    registers.mac.init_txrx_prefix();
    registers.mac.init_txrx_callbacks(DelaySlot::from_random(3));
    registers.mac.init_txrx_suffix();
    walker_enable(&mut walker, WalkerEnable::Disabled);
    registers.mac.init_receive_policies();
    registers.mac.init_he_prefix();
    registers.mac.init_he_suffix();
    registers.mac.init_last_rx_buffer();
    registers.configure_phy_low_rate(PhyLowRate::Disabled);
    registers.mac.set_bb_rx_hang_time();
    registers.mac.initialize_crypto_bypass();
    registers.mac.init_antenna();
    registers.mac.init_tail();
    walker.modify_rx_control(|w| {
        w.set_rxbuf_reload_use_hw_beacon_enable();
    });
    registers.start_timer_update_by_slow_clock(MacRtcCalibration::from_osi_value(0x1_2345));
    let [one, two, three, four] = [
        Pti::from_bits(U32::constant::<1>()),
        Pti::from_bits(U32::constant::<2>()),
        Pti::from_bits(U32::constant::<3>()),
        Pti::from_bits(U32::constant::<4>()),
    ];
    registers.mac.init_priorities(ColdPriorities {
        receive_ack: two,
        default: four,
        trigger_based: [one, two, two, two, one, one, one],
        beamforming: [one, two, two],
        multi_target: [three, three],
    });
    registers
        .mac
        .publish_address(MacInterface::Station, STATION);
    registers
        .mac
        .publish_address(MacInterface::AccessPoint, ACCESS_POINT);
    registers.mac.disable_receive_policies();
    // The powers, and the core's opening.
    registers.mac.init_transmit_power(&powers());
    registers.mac.open_core();
    // The ring's cold publication: BASE is its first descriptor, written once
    // the descriptors are in memory.
    walker_published(&mut walker);
    // The walker's start, then the MAC's release.
    walker.order(Fence::All);
    walker_enable(&mut walker, WalkerEnable::Enabled);
    walker.order(Fence::All);
    registers.mac.release_stop_without_power_save();
    registers.select_wifi_no_power_save_regdma_link();
    // The product's MAC is let go with its run here: its timers are stopped.
    registers.stop_station_tbtt();
    registers.stop_station_tsf();
    registers.stop_softap_tsf();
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
    let answers: fn() -> Answer = || ready;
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
