//! The sender's transmit half: frames of case C (`tasks/154`, `159`) or of
//! cell E (`tasks/161`) on the ordinary queue, each awaited, to the peer
//! the session learned, with the direct-MPDU profile at 6 Mb/s.
use super::{Duration, Failure, Timer, service, wait_micros};
use crate::radio::Sources;
use oer_chips_esp32s31_hal::radio::ieee80211::tx_frame::{TxCapacity, TxEntry, TxFrame};
use oer_chips_esp32s31_hal::{
    radio::ieee80211::dma::tx_storage::{PinnedTxDmaStorage, TxDmaAccess, TxDmaStorage},
    system::memory::dma_static::{PlacedTxLease, PlacedTxPool},
    system::owner::RadioAccess,
    types::{
        MacInterface, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram,
        MacLegacyTxResponse, MacTxControlFrame, MacTxDetachOutcome, MacTxDetachReason,
        MacTxProtection, MacTxQueueIndex,
    },
};
use oer_portable_bounded::Length;
use oer_portable_memory::{PinnedDmaTxPool, PinnedDmaTxRadioLease};
use service::Rate;

/// Case C's longest frame (`tasks/154`, `159`): the provenance series' 1 500.
pub(super) const FRAME: usize = 1_500;
/// The TX metadata entry before the frame in its buffer
/// (`WIFI_TX_METADATA_ENTRY`): the first word holds the MPDU's length with
/// its FCS, the second is zero.
const METADATA: usize = 8;
/// The FCS the hardware appends, its room left zero after the frame.
const FCS: usize = 4;
/// A pool slot: a frame of [`FRAME`] with its metadata and FCS room.
const SLOT: usize = METADATA + FRAME + FCS;
/// The ordinary frames' slot and one spare.
const SLOTS: usize = 2;
/// The ordinary frames' slot.
pub(super) const ORDINARY_SLOT: u8 = (SLOTS - 1) as u8;
/// The queue's timeout of the backend's direct-MPDU profile.
pub(super) const TIMEOUT: u16 = 0x03ff;
/// How long a frame's completion is awaited.
pub(super) const COMPLETION_MS: u32 = 20;
/// The transmit queue every frame goes on.
const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Zero;

type Pool = PinnedDmaTxPool<SLOT, 0, 0, SLOTS>;
type Placed = PlacedTxPool<SLOT, 0, 0, SLOTS>;
pub(super) type Lease = PlacedTxLease<PinnedDmaTxRadioLease<'static, SLOT, 0, 0>>;
pub(super) type Descriptor = PinnedTxDmaStorage<Lease>;

/// Where the pinned pool lives for the run.
static POOL_PLACE: static_cell::StaticCell<Placed> = static_cell::StaticCell::new();
oer_chips_esp32s31_hal::dma_static! {
    static TX_POOL: Pool = zeroed in ".dma.bss.case_c_sender_tx_pool";
    static TX_ORDINARY: TxDmaStorage = zeroed in ".dma.bss.case_c_sender_tx_ordinary";
}

/// The phases the transmit half's failures name.
pub(super) mod tx_phase {
    pub const POOL: u32 = 30;
    pub const FRAME: u32 = 32;
    pub const START: u32 = 33;
    pub const COMPLETION: u32 = 34;
    pub const RELEASE: u32 = 35;
}

/// The bytes a frame of `length` octets takes in its buffer.
const fn transfer(length: usize) -> usize {
    METADATA + length + FCS
}

/// The legacy program of one frame: the backend's direct-MPDU profile
/// (`LegacyTxConfig::management`) at `rate`, answered by an ACK.
fn parameters(length: usize, air: Air, timeout: u16) -> MacLegacyTxParameters {
    MacLegacyTxParameters {
        control: MacTxControlFrame {
            protection: MacTxProtection::None,
            rate: MacLegacyRate::Ofdm6M,
            power_primary: 0,
            power_alternate: 0,
        },
        rate: legacy(air.rate),
        // The PSDU: the MPDU and the FCS the hardware appends.
        signal: (length + 4) as u16,
        data_power: air.power,
        timeout,
        scheduler_priority: 1,
        packet_priority: 1,
        priority_count: 1,
        aifsn: 2,
        contention_window: 0,
        interface: MacInterface::Station,
        response: MacLegacyTxResponse::Ack,
        hardware_key_selector: 0,
    }
}

/// A frame's air: its rate and the data power code at it.
#[derive(Clone, Copy)]
pub(super) struct Air {
    pub(super) rate: Rate,
    pub(super) power: u8,
}

/// The MAC's rate of the service's rate.
const fn legacy(rate: Rate) -> MacLegacyRate {
    match rate {
        Rate::Ofdm6M => MacLegacyRate::Ofdm6M,
        Rate::Ofdm9M => MacLegacyRate::Ofdm9M,
        Rate::Ofdm12M => MacLegacyRate::Ofdm12M,
        Rate::Ofdm18M => MacLegacyRate::Ofdm18M,
        Rate::Ofdm24M => MacLegacyRate::Ofdm24M,
        Rate::Ofdm36M => MacLegacyRate::Ofdm36M,
        Rate::Ofdm48M => MacLegacyRate::Ofdm48M,
        Rate::Ofdm54M => MacLegacyRate::Ofdm54M,
    }
}

/// The pool, held for the whole run.
pub(super) struct Frames {
    pool: &'static Placed,
    /// The data power code at each rate, in [`Rate`]'s order: the calibrated
    /// profile's, under the regulatory ceiling.
    powers: [u8; 8],
}

impl Frames {
    /// A frame's air at `rate`, with the data power code at it.
    pub(super) const fn air(&self, rate: Rate) -> Air {
        Air {
            rate,
            power: self.power(rate),
        }
    }

    /// The data power code at `rate`.
    const fn power(&self, rate: Rate) -> u8 {
        let [p6, p9, p12, p18, p24, p36, p48, p54] = self.powers;
        match rate {
            Rate::Ofdm6M => p6,
            Rate::Ofdm9M => p9,
            Rate::Ofdm12M => p12,
            Rate::Ofdm18M => p18,
            Rate::Ofdm24M => p24,
            Rate::Ofdm36M => p36,
            Rate::Ofdm48M => p48,
            Rate::Ofdm54M => p54,
        }
    }

    /// Slot `slot`'s frame of `length` octets, each `byte(offset)`, behind
    /// its TX metadata, as the radio holds it.
    pub(super) fn lease_frame(
        &self,
        slot: u8,
        length: usize,
        byte: impl Fn(usize) -> u8,
    ) -> Result<Lease, Failure> {
        let frame = length;
        let head = ((frame + FCS) as u32).to_le_bytes();
        let length = Length::new(transfer(frame)).map_err(|_| (tx_phase::FRAME, 0))?;
        let network = self
            .pool
            .claim_network(slot)
            .map_err(|_| (tx_phase::FRAME, 1 | u32::from(slot) << 8))?;
        let _published = network.publish(length, |bytes| {
            for (offset, cell) in bytes.iter_mut().enumerate() {
                *cell = match (head.get(offset), offset.checked_sub(METADATA)) {
                    (Some(byte), _) => *byte,
                    (None, Some(at)) if at < frame => byte(at),
                    _ => 0,
                };
            }
        });
        self.pool
            .claim_radio(slot)
            .map_err(|_| (tx_phase::FRAME, 2 | u32::from(slot) << 8))
    }
}

/// A descriptor with its frame attached, reserved and its queue started.
pub(super) fn start(
    access: &mut RadioAccess,
    descriptor: &mut Descriptor,
    lease: Lease,
    length: usize,
    air: Air,
    timeout: u16,
) -> Result<(), Failure> {
    start_keyed(access, descriptor, lease, length, air, timeout, 0)
}

/// [`start`] under hardware key `key`: the MAC seals the frame with that
/// entry's key and appends its MIC, for which `length` already holds room.
pub(super) fn start_keyed(
    access: &mut RadioAccess,
    descriptor: &mut Descriptor,
    lease: Lease,
    length: usize,
    air: Air,
    timeout: u16,
    key: u8,
) -> Result<(), Failure> {
    descriptor.attach(lease).map_err(|_| (tx_phase::START, 1))?;
    let TxDmaAccess::Free(mut free) = descriptor.access() else {
        return Err((tx_phase::START, 2));
    };
    // The HAL's layout: the entry, the frame, its FCS room; the descriptor's
    // capacity the transfer rounded up to a word.
    let frame = TxFrame::lay_out(
        free.buffer_mut().map_err(|_| (tx_phase::START, 3))?,
        length,
        0,
        TxEntry::default(),
        TxCapacity::Minimal,
    )
    .map_err(|_| (tx_phase::START, 3))?;
    free.reserve(frame).map_err(|_| (tx_phase::START, 3))?;
    let publication = descriptor.publication().map_err(|_| (tx_phase::START, 4))?;
    let mut parameters = parameters(length, air, timeout);
    parameters.hardware_key_selector = key;
    let program = MacLegacyTxProgram::new(&publication, parameters).ok_or((tx_phase::START, 5))?;
    let mut hal = access.wifi_mac_hal();
    hal.prepare_bound_legacy_tx(&publication, QUEUE, program)
        .map_err(|_| (tx_phase::START, 6))?;
    hal.start_bound_tx(publication, QUEUE, || {})
        .map_err(|_| (tx_phase::START, 7))?;
    Ok(())
}

/// How one ordinary frame ended: its completion's status.
#[derive(Clone, Copy)]
pub(super) struct Ended {
    pub(super) status: u32,
}

/// Where a frame stands after its failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Frame {
    /// The queue was aborted and the descriptor taken back: the next frame
    /// goes.
    Reclaimed,
    /// The frame may still be the hardware's: no frame goes again.
    Held,
}

/// The failure of a completion that did not come within its bound, its
/// frame reclaimed by the queue's abort.
pub(super) const RECLAIMED: Failure = (tx_phase::COMPLETION, 1);

/// Where a frame stands after `failure`.
pub(super) fn frame_after(failure: Failure) -> Frame {
    if failure == RECLAIMED {
        Frame::Reclaimed
    } else {
        Frame::Held
    }
}

/// Await the queue's completion for at most [`COMPLETION_MS`]; the
/// descriptor is free again and its lease back in the pool.
///
/// Past the bound the queue is aborted ([`MacTxAbortCause::Forced`]: the
/// medium may hold a frame past the queue's own timeout without its edge)
/// and the descriptor released, answering [`RECLAIMED`]. When the MAC had
/// already taken the frame ([`MacTxAbortOutcome::OnAir`]), its completion
/// is awaited once more for the same bound.
pub(super) async fn await_completion(
    access: &mut RadioAccess,
    descriptor: &mut Descriptor,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Ended, Failure> {
    use oer_chips_esp32s31_hal::types::{MacTxAbortCause, MacTxAbortOutcome};
    if let Some(observation) = completion_within(access, timer).await? {
        return complete(access, descriptor, observation);
    }
    match access
        .wifi_mac_hal()
        .abort_tx_queue(QUEUE, MacTxAbortCause::Forced, timer, |aborted| {
            descriptor.release_aborted(aborted)
        }) {
        MacTxAbortOutcome::Aborted(Ok(())) => {
            let _lease = descriptor.detach();
            Err(RECLAIMED)
        }
        MacTxAbortOutcome::Aborted(Err(_)) => Err((tx_phase::RELEASE, 5)),
        MacTxAbortOutcome::NoEdge => Err((tx_phase::COMPLETION, 3)),
        MacTxAbortOutcome::OnAir => match completion_within(access, timer).await? {
            Some(observation) => complete(access, descriptor, observation),
            None => Err((tx_phase::COMPLETION, 2)),
        },
    }
}

/// The queue's completion if it comes within [`COMPLETION_MS`].
async fn completion_within(
    access: &mut RadioAccess,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Option<oer_chips_esp32s31_hal::types::MacTxCompletionObservation>, Failure> {
    let end = timer
        .now()
        .checked_add(Duration::from_millis(COMPLETION_MS))
        .ok_or((tx_phase::COMPLETION, 0))?;
    loop {
        if let Some(observation) = access.wifi_mac_hal().take_tx_completion(QUEUE) {
            return Ok(Some(observation));
        }
        if timer.now() >= end {
            return Ok(None);
        }
        wait_micros(timer, 50).await;
    }
}

/// A completion taken: the descriptor released by the queue's detach.
fn complete(
    access: &mut RadioAccess,
    descriptor: &mut Descriptor,
    observation: oer_chips_esp32s31_hal::types::MacTxCompletionObservation,
) -> Result<Ended, Failure> {
    descriptor
        .mark_completed()
        .map_err(|_| (tx_phase::RELEASE, 3))?;
    match access.wifi_mac_hal().with_tx_queue_detached(
        QUEUE,
        MacTxDetachReason::Completed,
        |detached| descriptor.release_completed(detached),
    ) {
        MacTxDetachOutcome::Detached(Ok(())) => {}
        _ => return Err((tx_phase::RELEASE, 4)),
    }
    let _lease = descriptor.detach();
    Ok(Ended {
        status: u32::from(observation.status()),
    })
}

/// A frame's three addresses (IEEE 802.11-2020 9.3.2.1): Address 1 the
/// receiver (the peer, or a group address), Address 2 the transmitter,
/// Address 3 the BSSID (the peer).
#[derive(Clone, Copy)]
pub(super) struct Addresses {
    pub(super) receiver: [u8; 6],
    pub(super) transmitter: [u8; 6],
    pub(super) bssid: [u8; 6],
}

/// One non-QoS Data frame: its addresses, its `length` octets (without its
/// FCS), the sender's frame number `sequence` and its rate.
#[derive(Clone, Copy)]
pub(super) struct Data {
    pub(super) addresses: Addresses,
    pub(super) length: usize,
    pub(super) sequence: u16,
    pub(super) rate: Rate,
}

/// The frame `data` sent, awaited: its completion's status.
///
/// IEEE 802.11-2020 9.3.2.1: Frame Control (type Data, subtype Data),
/// Duration, the three addresses, Sequence Control, then the body.
pub(super) async fn single(
    frames: &Frames,
    ordinary: &mut Descriptor,
    access: &mut RadioAccess,
    data: Data,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Ended, Failure> {
    let Data {
        addresses,
        length,
        sequence,
        ..
    } = data;
    let mut header = [0_u8; 24];
    header[0] = 0x08;
    // Sequence Control (9.2.4.4): the sender's frame number, fragment 0.
    let [low, high] = sequence.wrapping_shl(4).to_le_bytes();
    header[22] = low;
    header[23] = high;
    for (cell, byte) in header[4..10].iter_mut().zip(addresses.receiver) {
        *cell = byte;
    }
    for (cell, byte) in header[10..16].iter_mut().zip(addresses.transmitter) {
        *cell = byte;
    }
    for (cell, byte) in header[16..22].iter_mut().zip(addresses.bssid) {
        *cell = byte;
    }
    let lease = frames.lease_frame(ORDINARY_SLOT, length, |offset| {
        header.get(offset).copied().unwrap_or(offset as u8)
    })?;
    start(
        access,
        ordinary,
        lease,
        length,
        frames.air(data.rate),
        TIMEOUT,
    )?;
    await_completion(access, ordinary, timer).await
}

/// The octets of a [`probe_request`]: its header and its two elements.
const PROBE_LENGTH: usize = 24 + 2 + service::PROBE_SSID.len() + 3;
/// Where the Supported Rates element begins.
const PROBE_RATES: usize = 26 + service::PROBE_SSID.len();
/// The SSID element's length octet.
const PROBE_SSID_LENGTH: u8 = {
    let length = service::PROBE_SSID.len();
    if length > 32 {
        panic!("an SSID holds at most 32 octets");
    }
    length as u8
};

/// The byte at `offset` of a Probe Request's filling, `extra` octets past
/// its shortest: Vendor Specific elements (IEEE 802.11-2020 9.4.2.25,
/// element ID 221) of at most 255 octets each, none of one octet, their
/// bodies each byte its offset's low byte, but the first element's first
/// two: the sender's frame number `sequence`.
fn filling(offset: usize, extra: usize, sequence: u16) -> u8 {
    let [low, high] = sequence.to_le_bytes();
    match (offset, extra >= 4) {
        (2, true) => return low,
        (3, true) => return high,
        _ => {}
    }
    let (mut at, mut left) = (0_usize, extra);
    while left > 0 {
        let mut size = left.min(257);
        if left.saturating_sub(size) == 1 {
            size = size.saturating_sub(1);
        }
        if offset < at.saturating_add(size) {
            return match offset.saturating_sub(at) {
                0 => 221,
                1 => u8::try_from(size.saturating_sub(2)).unwrap_or(u8::MAX),
                _ => oer_portable_bounded::bits::U8::<8>::field_usize::<0>(offset).get(),
            };
        }
        at = at.saturating_add(size);
        left = left.saturating_sub(size);
    }
    0
}

/// One broadcast Probe Request from `station` of `length` octets (its
/// shortest, [`PROBE_LENGTH`], up to the slot's), the sender's frame number
/// `sequence` in its Sequence Control and its filling, awaited: its
/// completion's status.
///
/// IEEE 802.11-2020 9.3.3.9: Frame Control (type Management, subtype Probe
/// Request), Duration, Address 1 and Address 3 the broadcast address,
/// Address 2 the transmitter, Sequence Control; then the SSID element
/// (9.4.2.2, element ID 0) of [`service::PROBE_SSID`], never the wildcard,
/// and the Supported Rates element (9.4.2.3, element ID 1) with 6 Mb/s.
pub(super) async fn probe_request(
    frames: &Frames,
    ordinary: &mut Descriptor,
    access: &mut RadioAccess,
    station: [u8; 6],
    length: usize,
    sequence: u16,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Ended, Failure> {
    #[expect(
        clippy::manual_clamp,
        reason = "`Ord::clamp` asserts its bounds at run time; this form has no panic path"
    )]
    let length = length.max(PROBE_LENGTH).min(FRAME);
    let extra = length.saturating_sub(PROBE_LENGTH);
    let mut frame = [0_u8; PROBE_LENGTH];
    frame[0] = 0x40;
    let [low, high] = sequence.wrapping_shl(4).to_le_bytes();
    frame[22] = low;
    frame[23] = high;
    for (cell, byte) in frame[4..10].iter_mut().zip([0xff; 6]) {
        *cell = byte;
    }
    for (cell, byte) in frame[10..16].iter_mut().zip(station) {
        *cell = byte;
    }
    for (cell, byte) in frame[16..22].iter_mut().zip([0xff; 6]) {
        *cell = byte;
    }
    let ssid = service::PROBE_SSID;
    frame[24] = 0;
    frame[25] = PROBE_SSID_LENGTH;
    for (cell, byte) in frame[26..].iter_mut().zip(ssid) {
        *cell = *byte;
    }
    frame[PROBE_RATES] = 1;
    frame[PROBE_RATES + 1] = 1;
    frame[PROBE_RATES + 2] = 0x0c;
    let lease = frames.lease_frame(ORDINARY_SLOT, length, |offset| {
        frame
            .get(offset)
            .copied()
            .unwrap_or_else(|| filling(offset.saturating_sub(PROBE_LENGTH), extra, sequence))
    })?;
    start(
        access,
        ordinary,
        lease,
        length,
        frames.air(Rate::Ofdm6M),
        TIMEOUT,
    )?;
    await_completion(access, ordinary, timer).await
}

/// The ordinary queue as the MAC holds it now, in the service's words.
pub(super) fn queue_state(access: &mut RadioAccess) -> service::QueueState {
    use oer_chips_esp32s31_hal::types::MacTxQueueOwnership;
    let snapshot = access.wifi_mac_hal().ordinary_tx_queue_snapshot(QUEUE);
    service::QueueState {
        ownership: match snapshot.ownership {
            MacTxQueueOwnership::Idle => service::QueueOwnership::Idle,
            MacTxQueueOwnership::Enabled => service::QueueOwnership::Enabled,
            MacTxQueueOwnership::Valid => service::QueueOwnership::Valid,
            MacTxQueueOwnership::Published => service::QueueOwnership::Published,
        },
        raised: service::QueueRaised {
            completion: if snapshot.pending.completion() {
                service::QueueEvent::Raised
            } else {
                service::QueueEvent::Clear
            },
            timeout: if snapshot.pending.timeout() {
                service::QueueEvent::Raised
            } else {
                service::QueueEvent::Clear
            },
            collision: if snapshot.pending.collision() {
                service::QueueEvent::Raised
            } else {
                service::QueueEvent::Clear
            },
        },
        active_state: snapshot.mac_active_state,
        hang: service::HangCounters {
            rx: snapshot.hang.rx,
            tx: snapshot.hang.tx,
            rx_tx_hang: snapshot.hang.rx_tx_hang,
            rx_tx_panic: snapshot.hang.rx_tx_panic,
        },
    }
}

/// The ordinary queue's power codes as the MAC holds them now (`WIFI_MAC`
/// queue `POWER`, read through the HAL's queue snapshot), as snapshot
/// readings: the data primary and alternate, then the RTS primary and
/// alternate.
pub(super) fn queue_power(access: &mut RadioAccess) -> [service::Reading; 4] {
    let codes = access
        .wifi_mac_hal()
        .ordinary_tx_queue_snapshot(QUEUE)
        .power_codes;
    let mut index = 0_u8;
    codes.map(|code| {
        let reading = service::Reading {
            item: service::Item::MacTxQueuePower,
            index,
            value: service::Value::Signed(i32::from(code)),
        };
        index = index.saturating_add(1);
        reading
    })
}

/// The pool and the ordinary descriptor, made once a boot: every round
/// borrows them.
pub(super) fn prepare(sources: &Sources) -> Result<(Frames, Descriptor), Failure> {
    let pool =
        Placed::pin(TX_POOL.take().ok_or((tx_phase::POOL, 1))?).map_err(|_| (tx_phase::POOL, 2))?;
    let pool: &'static Placed = POOL_PLACE.try_init(pool).ok_or((tx_phase::POOL, 5))?;
    let ordinary: Descriptor =
        oer_chips_esp32s31_hal::radio::ieee80211::dma::tx_storage::TxDmaStorage::pin::<
            oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma,
            Lease,
        >(TX_ORDINARY.take().ok_or((tx_phase::POOL, 3))?)
        .map_err(|_| (tx_phase::POOL, 4))?;
    let frames = Frames {
        pool,
        powers: [
            Rate::Ofdm6M,
            Rate::Ofdm9M,
            Rate::Ofdm12M,
            Rate::Ofdm18M,
            Rate::Ofdm24M,
            Rate::Ofdm36M,
            Rate::Ofdm48M,
            Rate::Ofdm54M,
        ]
        // The stand's channel is 13 and no image turns channel 14's option
        // on: no channel's cap applies (`PhyState::channel_power_cap`).
        .map(|rate| {
            sources
                .tx_power
                .pair(
                    legacy(rate).code().to_u8(),
                    oer_chips_esp32s31_radio_phy::PhyChannelPowerCap::None,
                )
                .primary as u8
        }),
    };
    Ok((frames, ordinary))
}

/// TRIAL (tasks/699, not for a PR): an address no station of the stand
/// holds, locally administered.
const SILENT: [u8; 6] = [0x02, 0x00, 0x00, 0x69, 0x96, 0x99];

/// TRIAL (tasks/699): FNV-1a over `length` bytes at `at`, read volatile.
#[expect(unsafe_code, reason = "TRIAL (tasks/699): the slot read in place")]
fn trial_hash(at: *const u8, length: usize) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for offset in 0..length {
        // SAFETY: TRIAL: `at` is the frame's slot in the pool's DMA static,
        // live for the image; the MAC only reads it.
        let byte = unsafe { core::ptr::read_volatile(at.add(offset)) };
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    hash
}

/// TRIAL (tasks/699): the queue's three events now, unacknowledged.
fn trial_raised(access: &mut RadioAccess) -> (bool, bool, bool, u32) {
    use oer_chips_esp32s31_hal::types::MacTxQueueOwnership;
    let snapshot = access.wifi_mac_hal().ordinary_tx_queue_snapshot(QUEUE);
    let ownership = match snapshot.ownership {
        MacTxQueueOwnership::Idle => 0,
        MacTxQueueOwnership::Enabled => 1,
        MacTxQueueOwnership::Valid => 2,
        MacTxQueueOwnership::Published => 3,
    };
    let (c, t, x) = (
        snapshot.pending.completion(),
        snapshot.pending.timeout(),
        snapshot.pending.collision(),
    );
    let state = ownership
        | u32::from(c) << 4
        | u32::from(t) << 5
        | u32::from(x) << 6
        | u32::from(snapshot.mac_active_state) << 8;
    (c, t, x, state)
}

/// TRIAL (tasks/699): what a frame's memory was at its start.
struct Written {
    at: *mut u8,
    length: usize,
    hash: u32,
    word: u32,
}

/// TRIAL (tasks/699): compare the frame's memory with `written`, then
/// overwrite its body and watch the queue for the watch's length.
#[expect(
    unsafe_code,
    reason = "TRIAL (tasks/699): the released slot overwritten"
)]
async fn after_proof(
    access: &mut RadioAccess,
    written: &Written,
    word: u32,
    record: &mut service::TxFactRecord,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) {
    let hash = trial_hash(written.at.cast_const(), written.length);
    if hash != written.hash || word != written.word {
        record.changed = record.changed.saturating_add(1);
        if record.first_changed == u32::MAX {
            record.first_changed = if word != written.word {
                0xffff_0000
            } else {
                hash
            };
        }
    }
    // The body after the entry and the 24-octet header: a pattern the
    // receiver does not count as the sender's.
    for offset in (METADATA + 24)..written.length.saturating_sub(FCS) {
        // SAFETY: TRIAL: the slot, released by the proof just taken.
        unsafe { core::ptr::write_volatile(written.at.add(offset), 0xa5) };
    }
    let start = timer.now();
    let mut raised = false;
    loop {
        let (c, t, x, _) = trial_raised(access);
        raised |= c | t | x;
        let spent = timer.now().saturating_duration_since(start).as_micros();
        if spent >= u64::from(service::TX_FACT_WATCH_MICROS) {
            break;
        }
        wait_micros(timer, 100).await;
    }
    let (_, _, _, state) = trial_raised(access);
    if raised {
        record.raised_after = record.raised_after.saturating_add(1);
    }
    if state & 0xf != 0 {
        record.not_idle_after = record.not_idle_after.saturating_add(1);
    }
}

/// TRIAL (tasks/699): one completion taken: its status, then the detach;
/// the descriptor's word as the end found it.
fn trial_complete(
    access: &mut RadioAccess,
    descriptor: &mut Descriptor,
    record: &mut service::TxFactRecord,
) -> Result<u32, Failure> {
    let Some(observation) = access.wifi_mac_hal().take_tx_completion(QUEUE) else {
        return Err((tx_phase::COMPLETION, 9));
    };
    let status = observation.status();
    if let Some(slot) = record.statuses.get_mut(usize::from(status)) {
        *slot = slot.saturating_add(1);
    }
    record.last_detail = u32::from(observation.detail());
    let word = oer_portable_mmio::LayoutWord::word(descriptor.descriptor_word0());
    let _ = complete_taken(access, descriptor)?;
    Ok(word)
}

/// A completion already taken: the descriptor released by the detach.
fn complete_taken(access: &mut RadioAccess, descriptor: &mut Descriptor) -> Result<(), Failure> {
    descriptor
        .mark_completed()
        .map_err(|_| (tx_phase::RELEASE, 3))?;
    match access.wifi_mac_hal().with_tx_queue_detached(
        QUEUE,
        MacTxDetachReason::Completed,
        |detached| descriptor.release_completed(detached),
    ) {
        MacTxDetachOutcome::Detached(Ok(())) => {}
        _ => return Err((tx_phase::RELEASE, 4)),
    }
    let _lease = descriptor.detach();
    Ok(())
}

/// TRIAL (tasks/699): abort the queue; an aborted frame's word as the
/// abort found it, `None` when the frame was on the air.
fn trial_abort(
    access: &mut RadioAccess,
    descriptor: &mut Descriptor,
    cause: oer_chips_esp32s31_hal::types::MacTxAbortCause,
    record: &mut service::TxFactRecord,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Option<u32>, Failure> {
    use oer_chips_esp32s31_hal::types::MacTxAbortOutcome;
    let word = oer_portable_mmio::LayoutWord::word(descriptor.descriptor_word0());
    match access
        .wifi_mac_hal()
        .abort_tx_queue(QUEUE, cause, timer, |aborted| {
            descriptor.release_aborted(aborted)
        }) {
        MacTxAbortOutcome::Aborted(Ok(())) => {
            record.aborted = record.aborted.saturating_add(1);
            let _lease = descriptor.detach();
            Ok(Some(word))
        }
        MacTxAbortOutcome::Aborted(Err(_)) => Err((tx_phase::RELEASE, 5)),
        MacTxAbortOutcome::NoEdge => {
            record.no_edge = record.no_edge.saturating_add(1);
            Err((tx_phase::COMPLETION, 3))
        }
        MacTxAbortOutcome::OnAir => {
            record.on_air = record.on_air.saturating_add(1);
            Ok(None)
        }
    }
}

/// TRIAL (tasks/699): wait for the queue's first event for at most
/// `bound` µs: which, after how long, and the queue's state then.
async fn first_event(
    access: &mut RadioAccess,
    start: oer_portable_time::Instant,
    bound: u32,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Option<(bool, bool, bool, u32, u32)> {
    loop {
        let (c, t, x, state) = trial_raised(access);
        let spent = timer.now().saturating_duration_since(start).as_micros();
        if c | t | x {
            return Some((c, t, x, state, u32::try_from(spent).unwrap_or(u32::MAX)));
        }
        if spent >= u64::from(bound) {
            return None;
        }
        wait_micros(timer, 10).await;
    }
}

/// TRIAL (tasks/699): the frames of a [`service::TxFacts`], one at a time.
pub(super) async fn tx_facts(
    frames: &Frames,
    ordinary: &mut Descriptor,
    access: &mut RadioAccess,
    station: [u8; 6],
    peer: [u8; 6],
    request: service::TxFacts,
    sequence: &mut u16,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<service::TxFactRecord, (service::TxFactRecord, Failure)> {
    use oer_chips_esp32s31_hal::types::MacTxAbortCause;
    let mut record = service::TxFactRecord {
        least_micros: u32::MAX,
        first_changed: u32::MAX,
        ..service::TxFactRecord::default()
    };
    let receiver = match request.to {
        service::TxFactTo::Receiver => peer,
        service::TxFactTo::Silent => SILENT,
    };
    let length = usize::from(request.length);
    for _ in 0..request.frames {
        record.frames = record.frames.saturating_add(1);
        let mut header = [0_u8; 24];
        header[0] = 0x08;
        let [low, high] = sequence.wrapping_shl(4).to_le_bytes();
        *sequence = sequence.wrapping_add(1);
        header[22] = low;
        header[23] = high;
        for (cell, byte) in header[4..10].iter_mut().zip(receiver) {
            *cell = byte;
        }
        for (cell, byte) in header[10..16].iter_mut().zip(station) {
            *cell = byte;
        }
        for (cell, byte) in header[16..22].iter_mut().zip(receiver) {
            *cell = byte;
        }
        let lease = frames
            .lease_frame(ORDINARY_SLOT, length, |offset| {
                header.get(offset).copied().unwrap_or(offset as u8)
            })
            .map_err(|failure| (record, failure))?;
        let (at, slot) = {
            let bytes = lease.as_slice();
            (bytes.as_ptr().cast_mut(), transfer(length).min(bytes.len()))
        };
        let air = frames.air(Rate::Ofdm6M);
        let mut parameters = parameters(length, air, request.timeout);
        parameters.aifsn = request.aifsn;
        parameters.contention_window = request.contention_window;
        start_with(access, ordinary, lease, length, parameters).map_err(|f| (record, f))?;
        let started = timer.now();
        let written = Written {
            at,
            length: slot,
            hash: trial_hash(at.cast_const(), slot),
            word: oer_portable_mmio::LayoutWord::word(ordinary.descriptor_word0()),
        };
        match request.fact {
            service::TxFact::Released => {
                match first_event(access, started, COMPLETION_MS * 1_000, timer).await {
                    Some((true, timeout, _, _, _)) => {
                        record.completed = record.completed.saturating_add(1);
                        record.both = record.both.saturating_add(u16::from(timeout));
                        let word = trial_complete(access, ordinary, &mut record)
                            .map_err(|f| (record, f))?;
                        after_proof(access, &written, word, &mut record, timer).await;
                    }
                    _ => {
                        record.quiet = record.quiet.saturating_add(1);
                        return Err((record, (tx_phase::COMPLETION, 20)));
                    }
                }
            }
            service::TxFact::Aborted { abort_after_micros } => {
                if abort_after_micros != 0 {
                    wait_micros(timer, u64::from(abort_after_micros)).await;
                }
                match trial_abort(
                    access,
                    ordinary,
                    MacTxAbortCause::Forced,
                    &mut record,
                    timer,
                )
                .map_err(|f| (record, f))?
                {
                    Some(word) => after_proof(access, &written, word, &mut record, timer).await,
                    None => {
                        match first_event(access, started, COMPLETION_MS * 1_000, timer).await {
                            Some((true, _, _, _, _)) => {
                                record.completed = record.completed.saturating_add(1);
                                let _ = trial_complete(access, ordinary, &mut record)
                                    .map_err(|f| (record, f))?;
                            }
                            _ => {
                                record.quiet = record.quiet.saturating_add(1);
                                return Err((record, (tx_phase::COMPLETION, 21)));
                            }
                        }
                    }
                }
            }
            service::TxFact::Edge => {
                match first_event(access, started, service::TX_FACT_EDGE_MICROS, timer).await {
                    Some((completion, timeout, collision, state, micros)) => {
                        if record.frames == 1 {
                            record.first_state = state;
                        }
                        record.least_micros = record.least_micros.min(micros);
                        record.greatest_micros = record.greatest_micros.max(micros);
                        record.sum_micros = record.sum_micros.saturating_add(u64::from(micros));
                        if completion {
                            record.completed = record.completed.saturating_add(1);
                            record.both = record.both.saturating_add(u16::from(timeout));
                            let _ = trial_complete(access, ordinary, &mut record)
                                .map_err(|f| (record, f))?;
                            if timeout {
                                // The timeout's edge beside the completion:
                                // acknowledged by the abort's last step.
                                let mut aside = record;
                                let _ = trial_abort(
                                    access,
                                    ordinary,
                                    MacTxAbortCause::TimeoutEdge,
                                    &mut aside,
                                    timer,
                                );
                            }
                        } else if timeout {
                            record.timed_out = record.timed_out.saturating_add(1);
                            if trial_abort(
                                access,
                                ordinary,
                                MacTxAbortCause::TimeoutEdge,
                                &mut record,
                                timer,
                            )
                            .map_err(|f| (record, f))?
                            .is_none()
                            {
                                match first_event(access, timer.now(), COMPLETION_MS * 1_000, timer)
                                    .await
                                {
                                    Some((true, _, _, _, _)) => {
                                        let _ = trial_complete(access, ordinary, &mut record)
                                            .map_err(|f| (record, f))?;
                                    }
                                    _ => return Err((record, (tx_phase::COMPLETION, 22))),
                                }
                            }
                        } else {
                            let _ = collision;
                            record.collided = record.collided.saturating_add(1);
                            return Err((record, (tx_phase::COMPLETION, 23)));
                        }
                    }
                    None => {
                        record.quiet = record.quiet.saturating_add(1);
                        let _ = trial_abort(
                            access,
                            ordinary,
                            MacTxAbortCause::Forced,
                            &mut record,
                            timer,
                        )
                        .map_err(|f| (record, f))?;
                    }
                }
            }
        }
    }
    Ok(record)
}

/// TRIAL (tasks/699): [`start_keyed`] with the program's parameters given.
fn start_with(
    access: &mut RadioAccess,
    descriptor: &mut Descriptor,
    lease: Lease,
    length: usize,
    parameters: MacLegacyTxParameters,
) -> Result<(), Failure> {
    descriptor.attach(lease).map_err(|_| (tx_phase::START, 1))?;
    let TxDmaAccess::Free(mut free) = descriptor.access() else {
        return Err((tx_phase::START, 2));
    };
    let frame = TxFrame::lay_out(
        free.buffer_mut().map_err(|_| (tx_phase::START, 3))?,
        length,
        0,
        TxEntry::default(),
        TxCapacity::Minimal,
    )
    .map_err(|_| (tx_phase::START, 3))?;
    free.reserve(frame).map_err(|_| (tx_phase::START, 3))?;
    let publication = descriptor.publication().map_err(|_| (tx_phase::START, 4))?;
    let program = MacLegacyTxProgram::new(&publication, parameters).ok_or((tx_phase::START, 5))?;
    let mut hal = access.wifi_mac_hal();
    hal.prepare_bound_legacy_tx(&publication, QUEUE, program)
        .map_err(|_| (tx_phase::START, 6))?;
    hal.start_bound_tx(publication, QUEUE, || {})
        .map_err(|_| (tx_phase::START, 7))?;
    Ok(())
}
