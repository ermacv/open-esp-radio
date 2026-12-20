//! TRIAL (tasks/701, not for a PR): stand rows 1, 2 and 5 at the stop.
//!
//! The stop, as `stop`, with three key entries installed and receive
//! Block Ack entry 0 programmed before it; with a chain of the HAL's
//! transmit chain on queue 0 when the host asks for frames, started some
//! time before the stop's request. What the reset left of the keys and the
//! entry, the queue at each step, and the chain's bytes after the watch.
use super::transmit::{Frames, TIMEOUT, legacy_program, queue_state};
use super::{Failure, Timer, service, wait_micros};
use crate::radio::{Radio, WIDTH};
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::ieee80211::client::WifiClocksOn;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::receive::{RxRing, RxRingParts, WalkerEnabled};
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TxChain, TxChainParts, TxDescriptors, TxHeld, TxMpdu, TxTable,
};
use oer_chips_esp32s31_hal::radio::ieee80211::registers::WifiRxDmaRegisters;
use oer_chips_esp32s31_hal::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{Queue0, TxQueues, TxRight};
use oer_chips_esp32s31_hal::system::cycles::CycleCounter;
use oer_chips_esp32s31_hal::system::owner::{MacInterruptEnable, RadioAccess};
use oer_chips_esp32s31_hal::types::{
    MacCcmpKeyIdentity, MacCryptoInterface, MacInterface, MacKeyEntryIndex, MacKeyInstallOutcome,
    MacRxBlockAckEntryIndex, MacRxBlockAckStartingSequence, MacRxBlockAckTid, MacRxBlockAckWindow,
    MacSppMode, MacTxProgram,
};
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand};
use oer_portable_settle::SettleCounter;

/// The chain's seats.
const SEATS: usize = 3;
/// A seat's buffer: the entry, a frame of 1 500 octets, its FCS room.
const SIZE: usize = 1_536;
const BYTES: usize = SEATS * SIZE;
/// Where the MPDU begins in its buffer: after the entry.
const AT: usize = 8;

oer_portable_memory::arena! {
    /// The chain's buffers.
    pub(crate) SenderTx: window oer_chips_esp32s31_hal::layouts::DmaWindow, count 3, size 1536, floor 0,
        placed by oer_chips_esp32s31_hal::dma_static
        as oer_chips_esp32s31_hal::system::memory::dma_static::DmaStatic
        in block "case_c_sender_chain";
}
oer_chips_esp32s31_hal::dma_static! {
    static TX_TABLE: TxDescriptors<SEATS> = zeroed in block "case_c_sender_chain_table";
}
type Chain = TxChain<SenderTx, BYTES, SIZE, SEATS, Queue0>;
static CHAIN_PLACE: static_cell::StaticCell<MaybeUninit<Chain>> = static_cell::StaticCell::new();

/// The phase this trial's failures name.
const PHASE: u32 = 70;

/// The key the three entries hold.
const KEY: [u8; 16] = [
    0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xa9, 0xba, 0xcb, 0xdc, 0xed, 0xfe, 0x0f,
];

/// The three entries: 0, 1 and the last.
fn entries() -> Option<[MacKeyEntryIndex; 3]> {
    Some([
        MacKeyEntryIndex::new(0)?,
        MacKeyEntryIndex::new(1)?,
        MacKeyEntryIndex::new(MacKeyEntryIndex::MAX)?,
    ])
}

fn valid_bits(access: &mut RadioAccess, entries: [MacKeyEntryIndex; 3]) -> u8 {
    let hal = access.wifi_mac_hal();
    entries.iter().enumerate().fold(0_u8, |bits, (at, entry)| {
        bits | (u8::from(hal.ccmp_entry_is_valid(*entry)) << at)
    })
}

fn block_ack(
    access: &mut RadioAccess,
    index: MacRxBlockAckEntryIndex,
) -> Option<service::BlockAckFacts> {
    access
        .wifi_mac_hal()
        .rx_block_ack_entry_snapshot(index)
        .map(|entry| service::BlockAckFacts {
            enabled: entry.enabled,
            valid: entry.valid,
            write_enabled: entry.write_enabled,
            tid: entry.tid,
            peer: entry.peer,
            window: entry.window,
            current_sequence: entry.current_sequence,
            loaded_start_sequence: entry.loaded_start_sequence,
            bitmap_status: entry.bitmap_status,
            bitmap_load: entry.bitmap_load,
        })
}

/// Seat `seat`'s MPDU byte at `offset`: a non-QoS Data frame's header
/// (IEEE 802.11-2020 9.3.2.1) to `peer` from `station`, then a pattern.
fn mpdu_byte(seat: usize, offset: usize, peer: [u8; 6], station: [u8; 6]) -> u8 {
    match offset {
        0 => 0x08,
        4..10 => peer.get(offset - 4).copied().unwrap_or(0),
        10..16 => station.get(offset - 10).copied().unwrap_or(0),
        16..22 => peer.get(offset - 16).copied().unwrap_or(0),
        22 => (seat as u8) << 4,
        1..4 | 23 => 0,
        _ => (offset as u8) ^ ((seat as u8).wrapping_mul(0x40)),
    }
}

/// What the run keeps of the queue's rights while the chain is on it.
struct Rights {
    zero: TxRight<Queue0>,
    one: oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxIdle<
        oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::Queue1,
    >,
    two: oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxIdle<
        oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::Queue2,
    >,
    three: oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxIdle<
        oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::Queue3,
    >,
}

/// The stop with the facts. Every handle comes back home; the ring is
/// released as by the ordinary stop.
#[expect(
    clippy::too_many_arguments,
    reason = "trial: the stop's parts, as `stop`"
)]
pub(super) async fn run<'p, B, const RX_BYTES: usize, const N: usize>(
    radio: &mut Radio,
    access: &mut RadioAccess,
    mac_irq: &mut MacInterruptEnable,
    clocks_on: &WifiClocksOn,
    mut ring: Occupied<'p, RxRing<B, RX_BYTES, N, WifiRxDmaRegisters>>,
    enabled: WalkerEnabled,
    queues: TxQueues,
    cycles: CycleCounter,
    frames: &Frames,
    addresses: (/* peer */ [u8; 6], /* station */ [u8; 6]),
    request: service::StopFacts,
    timer: &impl Timer,
) -> Result<
    (
        service::StopFactRecord,
        RxRingParts<B, RX_BYTES, N, WifiRxDmaRegisters>,
    ),
    Failure,
>
where
    B: Brand<Window = oer_chips_esp32s31_hal::layouts::DmaWindow>,
{
    let (peer, station) = addresses;
    let entries = entries().ok_or((PHASE, 0))?;
    let ba_index = MacRxBlockAckEntryIndex::new(0).ok_or((PHASE, 1))?;
    // Row 1: three entries, as a station installs them.
    {
        let mut hal = access.wifi_mac_hal();
        hal.configure_ccmp_association(MacCryptoInterface::Station, MacSppMode::Unauthenticated);
        let identities = [
            MacCcmpKeyIdentity::Pairwise { peer },
            MacCcmpKeyIdentity::Group { key_id: 1 },
            MacCcmpKeyIdentity::Pairwise { peer: station },
        ];
        for (entry, identity) in entries.iter().zip(identities) {
            let outcome = hal.install_station_ccmp_entry(
                entry.get() as u8,
                identity,
                &KEY,
                MacSppMode::Unauthenticated,
            );
            if outcome != MacKeyInstallOutcome::Installed {
                return Err((PHASE, 2 | entry.get() << 8));
            }
        }
        // Row 2: entry 0 for the receiver, TID 0, from 100, a window of 64.
        hal.program_rx_block_ack_entry(
            ba_index,
            MacInterface::Station,
            peer,
            MacRxBlockAckTid::new(0).ok_or((PHASE, 3))?,
            MacRxBlockAckStartingSequence::new(100).ok_or((PHASE, 4))?,
            MacRxBlockAckWindow::new(63).ok_or((PHASE, 5))?,
        );
    }
    let keys_valid_before = valid_bits(access, entries);
    let key_words_before = access.wifi_mac_hal().ccmp_entry_words(entries[0]);
    let block_ack_before = block_ack(access, ba_index);

    // Row 5: the chain, when the host asks for frames.
    let TxQueues {
        zero,
        one,
        two,
        three,
    } = queues;
    let seats = usize::from(request.frames).min(SEATS);
    let length = usize::from(request.length);
    let table = TX_TABLE.take().ok_or((PHASE, 10))?;
    let table = TxTable::place::<ChipDma>(table).map_err(|_| (PHASE, 11))?;
    let (arena, fresh) = Arena::<SenderTx, BYTES>::claim().ok_or((PHASE, 12))?;
    let place = CHAIN_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((PHASE, 13))?;
    let mut chain = TxChain::build(place, TxChainParts { table, arena });
    let mut held: heapless::Vec<TxHeld<SenderTx, Queue0, SEATS>, SEATS> = heapless::Vec::new();
    let mut spare = heapless::Vec::<_, 3>::new();
    for (seat, mut handle) in fresh.enumerate() {
        if seat >= seats {
            spare.push(handle).map_err(|_| (PHASE, 14))?;
            continue;
        }
        let bytes = chain.arena().bytes_mut(&mut handle);
        for (offset, byte) in bytes.iter_mut().enumerate().skip(AT).take(length) {
            *byte = mpdu_byte(seat, offset - AT, peer, station);
        }
        let proof = chain
            .hold(
                handle,
                TxMpdu {
                    at: AT,
                    length,
                    hardware_mic_length: 0,
                },
                TxEntry::default(),
                TxCapacity::Minimal,
            )
            .map_err(|_| (PHASE, 15 | (seat as u32) << 8))?;
        held.push(proof).map_err(|_| (PHASE, 16))?;
    }
    let program = MacTxProgram::Legacy(
        legacy_program(length, frames.air(service::Rate::Ofdm6M), TIMEOUT).ok_or((PHASE, 17))?,
    );
    let zero = match held.first() {
        Some(first) => {
            let busy = chain.start(&mut access.wifi_mac_hal(), &zero, first, program);
            TxRight::Busy(busy)
        }
        None => TxRight::Idle(zero),
    };
    let rights = Rights {
        zero,
        one,
        two,
        three,
    };
    wait_micros(timer, u64::from(request.stop_after_micros)).await;

    // The stop: the walker's edge, the request and its hold, the reset.
    let queue_at_request = queue_state(access);
    mac_irq.mask_all_mac_interrupts();
    let edge = ring.stop_walker(enabled);
    let began = cycles.sample();
    let requested = access.wifi_mac_hal().request_stop(edge, &cycles);
    let request_cycles = cycles.sample().wrapping_sub(began);
    let queue_after_hold = queue_state(access);
    let (_reset, stopped) = radio.reset_stopped_wifi_mac_block(clocks_on, requested, WIDTH);
    let queue_after_reset = queue_state(access);
    let keys_valid_after = valid_bits(access, entries);
    let key_words_after = access.wifi_mac_hal().ccmp_entry_words(entries[0]);
    let key_nonzero_after = entries.map(|entry| {
        access
            .wifi_mac_hal()
            .ccmp_entry_words(entry)
            .iter()
            .filter(|word| **word != 0)
            .count() as u8
    });
    let block_ack_after = block_ack(access, ba_index);
    wait_micros(timer, u64::from(service::TX_FACT_WATCH_MICROS)).await;
    let queue_after_watch = queue_state(access);

    // Every right back to the reset; the chain's frames held again.
    let resets = stopped.transmit.split();
    let Rights {
        zero,
        one,
        two,
        three,
    } = rights;
    chain.reclaim(resets.zero, zero);
    resets.one.retire(one);
    resets.two.retire(two);
    resets.three.retire(three);
    let (parts, _place) = RxRing::release(ring, stopped.receive);

    // The chain's bytes against what was written.
    let mut chain_changed = 0_u16;
    let mut first_changed = u32::MAX;
    let mut homes = heapless::Vec::<_, SEATS>::new();
    for (seat, proof) in held.into_iter().enumerate() {
        let handle = chain.give_back(proof).map_err(|_| (PHASE, 20))?;
        let bytes = chain.arena().bytes(&handle);
        let psdu = ((length + 4) as u32).to_le_bytes();
        for (offset, byte) in bytes.iter().enumerate().take(AT + length) {
            let expected = match offset.checked_sub(AT) {
                Some(at) => mpdu_byte(seat, at, peer, station),
                None => psdu.get(offset).copied().unwrap_or(0),
            };
            if *byte != expected {
                chain_changed = chain_changed.saturating_add(1);
                if first_changed == u32::MAX {
                    first_changed = ((seat * SIZE) + offset) as u32;
                }
            }
        }
        homes.push(handle).map_err(|_| (PHASE, 21))?;
    }
    Ok((
        service::StopFactRecord {
            keys_valid_before,
            keys_valid_after,
            key_words_before,
            key_words_after,
            key_nonzero_after,
            block_ack_before,
            block_ack_after,
            queue_at_request,
            queue_after_hold,
            queue_after_reset,
            queue_after_watch,
            request_cycles,
            chain_changed,
            first_changed,
        },
        parts,
    ))
}
