//! TRIAL (tasks/701, the form of 94fd658e, feature `linked-chain`): the
//! sender's frames to the receiver through the HAL's queue device on queue
//! one, each buffer with its own descriptor beside the arena. Up to three
//! frames are laid out and wait here, with the probe, as laid frames; each
//! is sent as a single, its end awaited and settled, its frame back with
//! its descriptor's control word read; then the next.
use super::transmit::{self, Addresses, Air, COMPLETION_MS, TIMEOUT};
use super::{Duration, Failure, Timer, wait_micros};
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::layouts::DmaWindow;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxAborted, TxAirNow, TxFrames, TxLaid, TxLaidMpdu, TxLanes, TxPublication, TxQueueDevice,
};
use oer_chips_esp32s31_hal::radio::ieee80211::registers::MacTxProgram;
use oer_chips_esp32s31_hal::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{
    Queue0, Queue1, Queue2, Queue3, TxIdle, TxQueues, TxStopReset,
};
use oer_chips_esp32s31_hal::system::owner::RadioAccess;
use oer_chips_esp32s31_hal::types::{MacLegacyTxProgram, MacTxAbortCause};
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Handle};

/// The frames that wait at most: the arena's buffers.
pub(super) const CHAIN: usize = 3;
/// A buffer: the TX metadata entry, the longest frame and its FCS room.
const SIZE: usize = 8 + transmit::FRAME + 4;
const BYTES: usize = CHAIN * SIZE;
/// Where the MPDU begins in its buffer: after the metadata entry.
const MPDU_AT: usize = 8;

oer_portable_memory::arena! {
    /// The sender's transmit buffers.
    pub(crate) SenderTx: window DmaWindow, count 3, size 1512, floor 0,
        placed by oer_chips_esp32s31_hal::dma_static
        as oer_chips_esp32s31_hal::system::memory::dma_static::DmaStatic
        in block "case_c_sender_tx_chain";
}
oer_chips_esp32s31_hal::tx_descriptors! {
    /// The descriptors of [`SenderTx`], one a buffer.
    pub(crate) SenderTxLinks: for SenderTx, in block "case_c_sender_tx_links";
}

const _: () = {
    if SIZE != 1512 {
        panic!("the arena's buffer holds the longest frame");
    }
};

/// A frame's record as the probe keeps it: its sequence number.
type Record = u16;
type Device = TxQueueDevice<Queue1, Record>;
type Lanes = TxLanes<SenderTxLinks, Record, CHAIN>;
static DEVICE_PLACE: static_cell::StaticCell<MaybeUninit<Device>> = static_cell::StaticCell::new();
static LANES_PLACE: static_cell::StaticCell<MaybeUninit<Lanes>> = static_cell::StaticCell::new();

/// The phases the linked chains' failures name.
mod phase {
    pub const PREPARE: u32 = 70;
    pub const SEND: u32 = 71;
    pub const END: u32 = 72;
    pub const SETTLE: u32 = 73;
}

/// The queues' rights of the run: queue one's in its device, the others
/// idle; the buffers that wait or are free, the probe's.
pub(super) struct Held {
    zero: TxIdle<Queue0>,
    two: TxIdle<Queue2>,
    three: TxIdle<Queue3>,
    device: Occupied<'static, Device>,
    lanes: Occupied<'static, Lanes>,
    arena: Arena<SenderTx, BYTES>,
    free: heapless::Vec<Handle<SenderTx>, CHAIN>,
    waiting: heapless::Deque<(TxLaid<SenderTx>, Record), CHAIN>,
}

/// Queue one's device built on its idle right, the lanes claimed, the
/// arena's buffers free.
pub(super) fn hold(queues: TxQueues) -> Result<Held, Failure> {
    let TxQueues {
        zero,
        one,
        two,
        three,
    } = queues;
    let (arena, fresh) = Arena::<SenderTx, BYTES>::claim().ok_or((phase::PREPARE, 1))?;
    let lanes = LANES_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((phase::PREPARE, 2))?;
    let lanes = Lanes::claim::<ChipDma, BYTES>(lanes, &arena).map_err(|_| (phase::PREPARE, 3))?;
    let device = DEVICE_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((phase::PREPARE, 4))?;
    Ok(Held {
        zero,
        two,
        three,
        device: TxQueueDevice::build(device, one),
        lanes,
        arena,
        free: fresh.collect(),
        waiting: heapless::Deque::new(),
    })
}

/// The stop's transmit part: queue one's device stopped by the reset, the
/// chain on the air back; the rights retired.
pub(super) fn retire(held: Held, reset: TxStopReset) {
    let Held {
        zero,
        two,
        three,
        device,
        mut lanes,
        arena,
        mut free,
        waiting,
    } = held;
    let (_place, one) = TxQueueDevice::stop(device, &mut lanes, &arena, &reset, |laid, _| {
        let _kept = free.push(laid.into_handle());
    });
    for (laid, _) in waiting {
        let _kept = free.push(laid.into_handle());
    }
    let resets = reset.split();
    resets.zero.retire(zero);
    resets.one.retire(one);
    resets.two.retire(two);
    resets.three.retire(three);
}

/// What the frames of a burst came to.
pub(super) struct Burst {
    pub(super) ended: u16,
    pub(super) acknowledged: u16,
    pub(super) reclaimed: u16,
    /// The frames back whose descriptor's control word still read
    /// `TX_OWNED` after their completion.
    pub(super) owned_after_end: u16,
}

/// `frames` non-QoS Data frames of `length` octets to `addresses.receiver`,
/// laid out up to [`CHAIN`] at a time; each sent as a single, awaited and
/// settled before the next; a frame's body after its header each byte its
/// offset's low byte.
#[expect(
    clippy::too_many_arguments,
    reason = "TRIAL: the probe's burst over the queue device"
)]
pub(super) async fn burst(
    held: &mut Held,
    access: &mut RadioAccess,
    air: Air,
    addresses: Addresses,
    length: usize,
    sequence: &mut u16,
    frames: u16,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Burst, Failure> {
    let mut burst = Burst {
        ended: 0,
        acknowledged: 0,
        reclaimed: 0,
        owned_after_end: 0,
    };
    let program = MacLegacyTxProgram::new(transmit::parameters(length, air, TIMEOUT))
        .ok_or((phase::SEND, 1))?;
    let mut left = frames;
    while left > 0 {
        let count = usize::from(left).min(CHAIN);
        let laid = lay(held, addresses, length, sequence, count)?;
        for _ in 0..laid {
            send_single(held, access, program)?;
            match settle(held, access, timer).await? {
                Some((status, owned)) => {
                    burst.ended = burst.ended.saturating_add(1);
                    if status == 0 {
                        burst.acknowledged = burst.acknowledged.saturating_add(1);
                    }
                    if owned {
                        burst.owned_after_end = burst.owned_after_end.saturating_add(1);
                    }
                }
                None => burst.reclaimed = burst.reclaimed.saturating_add(1),
            }
        }
        left = left.saturating_sub(laid);
    }
    Ok(burst)
}

/// The oldest waiting frame sent as a single on the free air.
fn send_single(
    held: &mut Held,
    access: &mut RadioAccess,
    program: MacLegacyTxProgram,
) -> Result<(), Failure> {
    let Held {
        device,
        lanes,
        arena,
        waiting,
        ..
    } = held;
    let TxAirNow::Free(free) = device.now() else {
        return Err((phase::SEND, 2));
    };
    let first = waiting.pop_front().ok_or((phase::SEND, 3))?;
    let mut mac = access.wifi_mac_hal();
    let _on_air = free.send(
        &mut mac,
        lanes,
        arena,
        MacTxProgram::Legacy(program),
        TxPublication::default(),
        TxFrames {
            first,
            rest: core::iter::empty(),
        },
    );
    Ok(())
}

/// `count` frames laid out, each waiting with its sequence number: how
/// many.
fn lay(
    held: &mut Held,
    addresses: Addresses,
    length: usize,
    sequence: &mut u16,
    count: usize,
) -> Result<u16, Failure> {
    for _ in 0..count {
        let mut handle = held.free.pop().ok_or((phase::PREPARE, 5))?;
        let number = super::next(sequence);
        let header = header(addresses, number);
        let bytes = held.arena.whole_mut(&mut handle);
        for (offset, cell) in bytes.iter_mut().enumerate() {
            *cell = match offset.checked_sub(MPDU_AT) {
                Some(at) if at < length => header.get(at).copied().unwrap_or(at as u8),
                _ => 0,
            };
        }
        let mpdu = TxLaidMpdu {
            length,
            hardware_mic_length: 0,
        };
        let laid = match held.lanes.lay(
            &held.arena,
            handle,
            mpdu,
            TxEntry::default(),
            TxCapacity::Minimal,
        ) {
            Ok(laid) => laid,
            Err(refused) => {
                let _kept = held.free.push(refused.handle);
                return Err((phase::PREPARE, 7));
            }
        };
        if let Err((laid, _)) = held.waiting.push_back((laid, number)) {
            let _kept = held.free.push(laid.into_handle());
            return Err((phase::PREPARE, 6));
        }
    }
    Ok(u16::try_from(count).unwrap_or(u16::MAX))
}

/// The chain's end awaited for at most [`COMPLETION_MS`], then settled,
/// every frame back: its completion's status, and whether a frame's
/// descriptor still read `TX_OWNED` after it. Past the bound the queue is
/// aborted: `None` when that released the chain.
async fn settle(
    held: &mut Held,
    access: &mut RadioAccess,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Option<(u32, bool)>, Failure> {
    let end = timer
        .now()
        .checked_add(Duration::from_millis(COMPLETION_MS))
        .ok_or((phase::END, 0))?;
    let mut aborted = false;
    loop {
        let Held {
            device,
            lanes,
            arena,
            free,
            ..
        } = &mut *held;
        let mut mac = access.wifi_mac_hal();
        match device.now() {
            TxAirNow::OnAir(on_air) => {
                let on_air = match on_air.ended(&mut mac) {
                    Ok(_) => continue,
                    Err(on_air) => on_air,
                };
                if timer.now() < end {
                    wait_micros(timer, 50).await;
                    continue;
                }
                if aborted {
                    return Err((phase::END, 1));
                }
                aborted = true;
                match on_air.abort(
                    &mut mac,
                    lanes,
                    arena,
                    MacTxAbortCause::Forced,
                    timer,
                    |laid, _| {
                        let _kept = free.push(laid.into_handle());
                    },
                ) {
                    TxAborted::Released(_) => return Ok(None),
                    TxAborted::OnAir(_) => {}
                    TxAborted::NoEdge(_) => return Err((phase::END, 2)),
                }
            }
            TxAirNow::Ended(ended, observation) => {
                let status = u32::from(observation.status());
                let mut back = heapless::Vec::<TxLaid<SenderTx>, CHAIN>::new();
                let settled = ended.settle(&mut mac, lanes, arena, |laid, _| {
                    if let Err(laid) = back.push(laid) {
                        let _kept = free.push(laid.into_handle());
                    }
                });
                // What the MAC left in each frame's control word after its
                // completion, read before the frame goes back to the free.
                let mut owned = false;
                for laid in back {
                    owned |= lanes.control_word(&laid).tx_owned();
                    let _kept = free.push(laid.into_handle());
                }
                return match settled {
                    Ok(_) => Ok(Some((status, owned))),
                    Err(_) => Err((phase::SETTLE, 1)),
                };
            }
            TxAirNow::Free(_) => return Err((phase::END, 3)),
        }
    }
}

/// A non-QoS Data frame's header (IEEE 802.11-2020 9.3.2.1): Frame Control
/// (type Data, subtype Data), Duration, the three addresses, Sequence
/// Control with the sender's frame number `sequence`.
fn header(addresses: Addresses, sequence: u16) -> [u8; 24] {
    let mut header = [0_u8; 24];
    header[0] = 0x08;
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
    header
}
