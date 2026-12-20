//! TRIAL (tasks/701, the third trial, feature `linked-chain`): the sender's
//! frames to the receiver as chains of up to three linked buffers through
//! the HAL's queue device on queue one, each buffer with its own
//! descriptor beside the arena. A chain is prepared, sent, its end awaited
//! and settled, every frame back; then the next.
use super::transmit::{self, Addresses, Air, COMPLETION_MS, TIMEOUT};
use super::{Duration, Failure, Timer, wait_micros};
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::layouts::DmaWindow;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxMpdu;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxAborted, TxAirNow, TxFrameEnd, TxLaid, TxLinks, TxNextNow, TxPrefix, TxQueueDevice,
    TxSettlement, lay_out,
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

/// A chain's frames at most: the arena's buffers.
pub(super) const CHAIN: usize = 3;
/// A buffer: the TX metadata entry, the longest frame and its FCS room.
const SIZE: usize = 8 + transmit::FRAME + 4;
const BYTES: usize = CHAIN * SIZE;
/// Where the MPDU begins in its buffer: after the metadata entry.
const MPDU_AT: usize = 8;

oer_portable_memory::arena! {
    /// The sender's transmit buffers of the linked chains.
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

type Device = TxQueueDevice<Queue1, SenderTxLinks, CHAIN>;
type Links = TxLinks<SenderTxLinks, CHAIN>;
static DEVICE_PLACE: static_cell::StaticCell<MaybeUninit<Device>> = static_cell::StaticCell::new();
static LINKS_PLACE: static_cell::StaticCell<MaybeUninit<Links>> = static_cell::StaticCell::new();

/// The phases the linked chains' failures name.
mod phase {
    pub const PREPARE: u32 = 70;
    pub const SEND: u32 = 71;
    pub const END: u32 = 72;
    pub const SETTLE: u32 = 73;
}

/// The queues' rights of the run: queue one's in its device, the others
/// idle.
pub(super) struct Held {
    zero: TxIdle<Queue0>,
    two: TxIdle<Queue2>,
    three: TxIdle<Queue3>,
    device: Occupied<'static, Device>,
    links: Occupied<'static, Links>,
    arena: Arena<SenderTx, BYTES>,
    free: heapless::Vec<Handle<SenderTx>, CHAIN>,
}

/// Queue one's device built on its idle right, the links claimed, the
/// arena's buffers free.
pub(super) fn hold(queues: TxQueues) -> Result<Held, Failure> {
    let TxQueues {
        zero,
        one,
        two,
        three,
    } = queues;
    let (arena, fresh) = Arena::<SenderTx, BYTES>::claim().ok_or((phase::PREPARE, 1))?;
    let links = LINKS_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((phase::PREPARE, 2))?;
    let links = Links::claim::<ChipDma>(links).map_err(|_| (phase::PREPARE, 3))?;
    let device = DEVICE_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((phase::PREPARE, 4))?;
    Ok(Held {
        zero,
        two,
        three,
        device: TxQueueDevice::build(device, one),
        links,
        arena,
        free: fresh.collect(),
    })
}

/// The stop's transmit part: queue one's device stopped by its part of the
/// reset, every buffer back; the other rights retired.
pub(super) fn retire(held: Held, reset: TxStopReset) {
    let Held {
        zero,
        two,
        three,
        device,
        mut links,
        arena,
        mut free,
    } = held;
    let resets = reset.split();
    resets.zero.retire(zero);
    resets.two.retire(two);
    resets.three.retire(three);
    let _place = TxQueueDevice::stop(device, &mut links, &arena, resets.one, |handle, _| {
        let _kept = free.push(handle);
    });
}

/// What the chains of a burst came to.
pub(super) struct Burst {
    pub(super) ended: u16,
    pub(super) acknowledged: u16,
    pub(super) reclaimed: u16,
}

/// `frames` non-QoS Data frames of `length` octets to `addresses.receiver`,
/// prepared as chains of up to [`CHAIN`]; each chain sent a single at a
/// time, each single awaited and settled before the next; a frame's body
/// after its header each byte its offset's low byte.
#[expect(
    clippy::too_many_arguments,
    reason = "TRIAL: the probe's burst over the linked chain"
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
    };
    let program = MacLegacyTxProgram::new(transmit::parameters(length, air, TIMEOUT))
        .ok_or((phase::SEND, 1))?;
    let mut left = frames;
    while left > 0 {
        let count = usize::from(left).min(CHAIN);
        let chain = chain(held, addresses, length, sequence, count)?;
        for _ in 0..chain {
            send_single(held, access, program)?;
            match settle(held, access, timer).await? {
                Some(status) => {
                    burst.ended = burst.ended.saturating_add(1);
                    if status == 0 {
                        burst.acknowledged = burst.acknowledged.saturating_add(1);
                    }
                }
                None => burst.reclaimed = burst.reclaimed.saturating_add(1),
            }
        }
        left = left.saturating_sub(chain);
    }
    Ok(burst)
}

/// The prepared chain's first frame sent as a single on the free air; the
/// rest stays prepared.
fn send_single(
    held: &mut Held,
    access: &mut RadioAccess,
    program: MacLegacyTxProgram,
) -> Result<(), Failure> {
    let Held { device, links, .. } = held;
    let (TxAirNow::Free(free), TxNextNow::Ready(ready)) = device.now() else {
        return Err((phase::SEND, 2));
    };
    let mut mac = access.wifi_mac_hal();
    let (_on_air, _rest) = free.send(
        ready,
        TxPrefix::SINGLE,
        &mut mac,
        links,
        MacTxProgram::Legacy(program),
    );
    Ok(())
}

/// One chain of `count` frames laid and prepared: its frames.
fn chain(
    held: &mut Held,
    addresses: Addresses,
    length: usize,
    sequence: &mut u16,
    count: usize,
) -> Result<u16, Failure> {
    let mut laid: heapless::Vec<TxLaid<SenderTx, SIZE>, CHAIN> = heapless::Vec::new();
    for _ in 0..count {
        let mut handle = held.free.pop().ok_or((phase::PREPARE, 5))?;
        let header = header(addresses, super::next(sequence));
        let bytes = held.arena.bytes_mut(&mut handle);
        for (offset, cell) in bytes.iter_mut().enumerate() {
            *cell = match offset.checked_sub(MPDU_AT) {
                Some(at) if at < length => header.get(at).copied().unwrap_or(at as u8),
                _ => 0,
            };
        }
        let mpdu = TxMpdu {
            at: MPDU_AT,
            length,
            hardware_mic_length: 0,
        };
        match lay_out(
            &held.arena,
            handle,
            mpdu,
            TxEntry::default(),
            TxCapacity::Minimal,
        ) {
            Ok(frame) => {
                if laid.push(frame).is_err() {
                    return Err((phase::PREPARE, 6));
                }
            }
            Err((_, handle)) => {
                let _kept = held.free.push(handle);
                return Err((phase::PREPARE, 7));
            }
        }
    }
    let frames = u16::try_from(laid.len()).unwrap_or(u16::MAX);
    let mut laid = laid.into_iter();
    let first = laid.next().ok_or((phase::PREPARE, 8))?;
    let Held {
        device,
        links,
        arena,
        ..
    } = held;
    let (TxAirNow::Free(_), TxNextNow::Empty(empty)) = device.now() else {
        return Err((phase::PREPARE, 9));
    };
    let _ready = empty.prepare(links, arena, first, laid);
    Ok(frames)
}

/// The chain's end awaited for at most [`COMPLETION_MS`], then settled,
/// every frame back: its completion's status. Past the bound the queue is
/// aborted: `None` when that released the chain.
async fn settle(
    held: &mut Held,
    access: &mut RadioAccess,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Option<u32>, Failure> {
    let end = timer
        .now()
        .checked_add(Duration::from_millis(COMPLETION_MS))
        .ok_or((phase::END, 0))?;
    let mut aborted = false;
    loop {
        let Held {
            device,
            links,
            arena,
            free,
            ..
        } = &mut *held;
        let mut mac = access.wifi_mac_hal();
        match device.now() {
            (TxAirNow::OnAir(on_air), _) => {
                let on_air = match on_air.ended(&mut mac) {
                    Ok(_) => continue,
                    Err(on_air) => on_air,
                };
                if timer.now() < end {
                    drop(mac);
                    wait_micros(timer, 50).await;
                    continue;
                }
                if aborted {
                    return Err((phase::END, 1));
                }
                aborted = true;
                match on_air.abort(
                    &mut mac,
                    links,
                    arena,
                    MacTxAbortCause::Forced,
                    timer,
                    |handle, _| {
                        let _kept = free.push(handle);
                    },
                ) {
                    TxAborted::Released(_) => return Ok(None),
                    TxAborted::OnAir(_) => {}
                    TxAborted::NoEdge(_) => return Err((phase::END, 2)),
                }
            }
            (TxAirNow::Ended(ended, observation), next) => {
                let status = u32::from(observation.status());
                return match ended.settle(
                    next,
                    &mut mac,
                    links,
                    arena,
                    TxSettlement::new(
                        |_| TxFrameEnd::Released,
                        |_, _| {},
                        |handle, _| {
                            let _kept = free.push(handle);
                        },
                    ),
                ) {
                    Ok(_) => Ok(Some(status)),
                    Err(_) => Err((phase::SETTLE, 1)),
                };
            }
            (TxAirNow::Free(_), _) => return Err((phase::END, 3)),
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
