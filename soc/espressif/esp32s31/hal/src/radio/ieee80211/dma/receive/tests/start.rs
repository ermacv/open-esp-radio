//! The MAC's start whole, from its reset to its reception, over the registers:
//! every access of the preparation, of the core's opening, of the ring's cold
//! publication, of the walker's start and of the MAC's release, against the same
//! operations made one after another with literal values. What each operation
//! writes is its own tests' to hold; that it is made, when, and with what, is
//! held here.
//!
//! The fences are among the accesses; the journal holds no word of the
//! descriptors.

use core::future::Future as _;
use core::mem::MaybeUninit;
use core::task::{Context, Poll, Waker};
use oer_ip_espressif_wifi_mac_block::Pti;
use std::boxed::Box;
use std::vec::Vec;

use oer_ip_espressif_wifi_mac_block::{
    ColdPriorities, ColdStart, DelaySlot, registers::cold_handshake_control,
};
use oer_portable_machine_model::{JournalLog, Read, Unmarked, compare_runs};
use oer_portable_memory_dma::DmaRef;
use oer_portable_memory_dma::arena::{Arena, ArenaPlace, Brand, Handle};
use oer_portable_memory_dma::placed::SharedPlaced;
use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_portable_time_model::SkipClock;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;

use super::{BYTES, LONGEST, RING, TABLE_BASE};
use crate::layouts::DmaWindow;
use crate::radio::coex::CoexPti;
use crate::radio::ieee80211::client::ResetMac;
use crate::radio::ieee80211::dma::receive::{RxDescriptors, RxRing, RxRingParts, RxTable};
use crate::radio::ieee80211::init::{
    MacCoexEvent, MacCoexPti, MacCoexPtiSource, MacColdStartConfig, MacDelayEntropy,
    MacSlowClockCalibration, MacSlowClockCalibrationSource, MacTxPowerSource,
};
use crate::radio::ieee80211::registers::journal::{MacParts, with_mac_parts, words};
use crate::radio::phy::registers::journal::RadioMemories;
use crate::types::{
    MacInterface, MacRtcCalibration, MacTxPowerEntry, MacTxPowerPair, MacTxPowerTable, PhyLowRate,
};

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
impl MacTxPowerSource for Sources {
    fn mac_tx_power_pair(&mut self, entry: MacTxPowerEntry) -> MacTxPowerPair {
        pair(entry.index().get())
    }
}

/// The power of entry `entry`: another pair for each.
fn pair(entry: usize) -> MacTxPowerPair {
    let primary = i8::try_from(entry).expect("the table is short") + 1;
    MacTxPowerPair {
        primary,
        alternate: primary + 64,
    }
}

const STATION: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 2];

/// `run` over a MAC at its reset, every word `fill`.
fn over(log: &mut Log, fill: u32, run: impl for<'l> FnOnce(MacParts<'l, Answer, Unmarked>)) {
    let memories = RadioMemories::new(log, fill);
    with_mac_parts(&*log, memories, run).expect("each memory holds its block's window");
}

/// The product's start, its ring of the brand `B`.
fn product<B: Brand<Window = DmaWindow, Place = ArenaPlace<B, BYTES>>>(
    parts: MacParts<'_, Answer, Unmarked>,
) {
    let MacParts {
        access, mut walker, ..
    } = parts;
    let config = MacColdStartConfig {
        handshake_deadline: Duration::from_millis(1),
        station_address: STATION,
        access_point_address: ACCESS_POINT,
    };
    let (clock, mut sources) = (SkipClock::new(), Sources);
    let prepared = {
        let preparing =
            ResetMac::for_journal(access).prepare(&mut walker, &mut sources, &clock, config);
        let mut preparing = core::pin::pin!(preparing);
        match preparing
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(Ok((prepared, _outcome))) => prepared,
            Poll::Ready(Err((_at_rest, error))) => panic!("{error:?}"),
            Poll::Pending => panic!("a ready MAC is waited for"),
        }
    };
    let mut open = prepared.open();
    let (arena, fresh) = Arena::<B, BYTES>::claim().expect("one test a brand");
    let mut fresh: Vec<_> = fresh.collect();
    fresh.truncate(RING);
    let ring: [Handle<B>; RING] = fresh.try_into().ok().expect("the ring's buffers");
    let table: &'static ZeroedStatic<RxDescriptors<RING>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let parts = RxRingParts {
        table: RxTable::new(SharedPlaced::host(table, TABLE_BASE).expect("the table's address")),
        walker,
        arena,
        ring,
    };
    let mut place = MaybeUninit::uninit();
    let (mut ring, start) = RxRing::publish_cold::<LONGEST, _>(&mut place, parts, &mut open);
    let enabled = ring.enable_walker(start);
    open.start_receive(&enabled);
}

/// The same, operation by operation.
///
/// SOURCE: complete pinned `libpp.a[hal_mac.o]::hal_init` for the preparation's
/// order from the ready edge to the coexistence's priorities, and
/// `BLOB_LIBPP_MAC_CHANNEL_SWITCH` for the release; the core's hold, its opening
/// and the walker's first clear are this HAL's.
fn one_by_one(parts: MacParts<'_, Answer, Unmarked>) {
    let MacParts {
        mut access,
        mut walker,
        ..
    } = parts;
    let registers = &mut access.registers;
    walker.clear_mac_rx_walker_enable();
    walker.order_device_accesses();
    registers.mac.request_cold_start();
    assert_eq!(registers.mac.cold_start(), ColdStart::Ready);
    registers.mac.hold();
    registers.mac.init_txrx_prefix();
    registers.mac.init_txrx_callbacks(DelaySlot::from_random(3));
    registers.mac.init_txrx_suffix();
    walker.clear_mac_rx_walker_enable();
    registers.initialize_cold_receive_policy();
    registers.mac.init_he_prefix();
    registers.initialize_mac_tx_power(&MacTxPowerTable::new(core::array::from_fn(pair)));
    registers.mac.init_he_suffix();
    registers.mac.init_last_rx_buffer();
    registers.configure_phy_low_rate(PhyLowRate::Disabled);
    registers.mac.set_bb_rx_hang_time();
    registers.initialize_mac_crypto_bypass();
    registers.mac.init_antenna();
    registers.mac.init_tail();
    walker.enable_mac_rx_hw_beacon_reload();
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
    // The core's opening.
    registers.mac.open_core();
    // The ring's cold publication: BASE is its first descriptor, written once
    // the descriptors are in memory.
    walker.initialize_mac_rx_buffer_prefix();
    walker.configure_mac_rx_descriptor_window();
    walker.order_device_accesses();
    walker.write_mac_rx_descriptor_base(DmaRef::model(TABLE_BASE));
    walker.order_device_accesses();
    // The walker's start, then the MAC's release.
    walker.order_device_accesses();
    walker.publish_mac_rx_walker_enable();
    walker.order_device_accesses();
    registers.mac.release_stop_without_power_save();
    registers.select_wifi_no_power_save_regdma_link();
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
