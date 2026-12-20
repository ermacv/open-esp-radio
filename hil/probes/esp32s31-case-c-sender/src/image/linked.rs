//! TRIAL (tasks/701, the form of 94fd658e and the singles' run of
//! bdb4b86e; feature `linked-chain`): the sender's frames to the receiver
//! through the engine's book over the HAL's queue device on queue one,
//! each buffer with its own descriptor beside the arena. The book holds up
//! to [`CHAIN`] laid frames, one a buffer; each is sent as a single, its
//! end awaited and settled through the book. The probe's policy: the frame
//! [`KEPT`] is kept once, whatever its status, and goes again with Retry;
//! the frame [`WITHDRAWN`] is withdrawn from the first set of waiting
//! frames; a delivered frame's descriptor control word is read when it
//! comes back.
use super::transmit::{self, Addresses, Air, COMPLETION_MS, TIMEOUT};
use super::{Duration, Failure, Timer, wait_micros};
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::layouts::DmaWindow;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxAborted, TxAirNow, TxEnded, TxFrames, TxFree, TxLaid, TxLaidAccess, TxLaidMpdu, TxLanes,
    TxOnAir, TxPublication, TxQueueDevice,
};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::MacTxProgram;
use oer_chips_esp32s31_hal::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{
    Queue0, Queue1, Queue2, Queue3, TxIdle, TxQueues, TxStopReset,
};
use oer_chips_esp32s31_hal::system::owner::RadioAccess;
use oer_chips_esp32s31_hal::types::{MacLegacyTxProgram, MacTxAbortCause};
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Handle};
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, AirOf, EndedChain, FrameAccess, FreeAir, OnAirChain, OneQueuePort,
};
use oer_protocols_ieee80211_core_datapath::trial::{
    self as book, Book, Filled, Outcome, Published, Settled,
};

/// The frames that wait at most: the arena's buffers.
pub(super) const CHAIN: usize = 3;
/// A buffer: the TX metadata entry, the longest frame and its FCS room.
const SIZE: usize = 8 + transmit::FRAME + 4;
const BYTES: usize = CHAIN * SIZE;
/// The MSDU the probe keeps once and sends again with Retry.
pub(super) const KEPT: u16 = 1;
/// The MSDU the probe withdraws from the first set of waiting frames.
pub(super) const WITHDRAWN: u16 = 2;
/// Frame Control's second octet: the Retry bit (IEEE 802.11-2020
/// 9.2.4.1.6, bit 11 of the field).
const RETRY: u8 = 0x08;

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

/// A frame's record: the book's.
type Record = book::Record<CHAIN>;
type Laid = TxLaid<SenderTx>;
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
/// idle; the frames that wait, in the book; the buffers that do not, free.
pub(super) struct Held {
    zero: TxIdle<Queue0>,
    two: TxIdle<Queue2>,
    three: TxIdle<Queue3>,
    device: Occupied<'static, Device>,
    lanes: Occupied<'static, Lanes>,
    arena: Arena<SenderTx, BYTES>,
    free: heapless::Vec<Handle<SenderTx>, CHAIN>,
    book: Book<Laid, CHAIN>,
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
        book: Book::new(),
    })
}

/// The stop's transmit part: queue one's device stopped by the reset, the
/// chain on the air back; the waiting frames withdrawn; the rights
/// retired.
pub(super) fn retire(held: Held, reset: TxStopReset) {
    let Held {
        zero,
        two,
        three,
        device,
        mut lanes,
        arena,
        mut free,
        mut book,
    } = held;
    let (_place, one) = TxQueueDevice::stop(device, &mut lanes, &arena, &reset, |laid, _| {
        let _kept = free.push(laid.into_handle());
    });
    book.withdraw_all(|_, laid| {
        let _kept = free.push(laid.into_handle());
    });
    let resets = reset.split();
    resets.zero.retire(zero);
    resets.one.retire(one);
    resets.two.retire(two);
    resets.three.retire(three);
}

/// The book's port: queue one's device, its lanes, the arena and the MAC,
/// lent for one step of the book.
struct Port<'a, 'm> {
    device: &'a mut Device,
    lanes: &'a mut Lanes,
    arena: &'a Arena<SenderTx, BYTES>,
    mac: &'a mut WifiMacHal<'m>,
    program: MacTxProgram,
}

/// What the book writes in a frame it holds: the Retry bit and the
/// descriptor owned again.
struct RetryAccess<'a> {
    laid: TxLaidAccess<SenderTxLinks, CHAIN>,
    arena: &'a Arena<SenderTx, BYTES>,
}

struct PortFree<'p, 'm> {
    free: TxFree<'p, Queue1, Record>,
    lanes: &'p mut Lanes,
    arena: &'p Arena<SenderTx, BYTES>,
    mac: &'p mut WifiMacHal<'m>,
    program: MacTxProgram,
}

struct PortOnAir<'p, 'm> {
    on_air: TxOnAir<'p, Queue1, Record>,
    lanes: &'p mut Lanes,
    arena: &'p Arena<SenderTx, BYTES>,
    mac: &'p mut WifiMacHal<'m>,
    program: MacTxProgram,
}

struct PortEnded<'p, 'm> {
    ended: TxEnded<'p, Queue1, Record>,
    lanes: &'p mut Lanes,
    arena: &'p Arena<SenderTx, BYTES>,
    mac: &'p mut WifiMacHal<'m>,
    program: MacTxProgram,
}

impl<'m> OneQueuePort<Record> for Port<'_, 'm> {
    type Frame = Laid;
    type Access<'p>
        = RetryAccess<'p>
    where
        Self: 'p;
    type Free<'p>
        = PortFree<'p, 'm>
    where
        Self: 'p;
    type OnAir<'p>
        = PortOnAir<'p, 'm>
    where
        Self: 'p;
    type Ended<'p>
        = PortEnded<'p, 'm>
    where
        Self: 'p;

    fn queue(&mut self) -> (RetryAccess<'_>, AirOf<'_, Self, Record>) {
        let Self {
            device,
            lanes,
            arena,
            mac,
            program,
        } = self;
        let access = RetryAccess {
            laid: lanes.laid_access(),
            arena,
        };
        let (arena, program) = (&**arena, *program);
        let air = match device.now() {
            TxAirNow::Free(free) => AirNow::Free(PortFree {
                free,
                lanes,
                arena,
                mac,
                program,
            }),
            TxAirNow::OnAir(on_air) => AirNow::OnAir(PortOnAir {
                on_air,
                lanes,
                arena,
                mac,
                program,
            }),
            TxAirNow::Ended(ended, _) => AirNow::Ended(PortEnded {
                ended,
                lanes,
                arena,
                mac,
                program,
            }),
        };
        (access, air)
    }
}

impl FrameAccess<Laid> for RetryAccess<'_> {
    fn mark_retry(&self, frame: &mut Laid) {
        let head = self.laid.mpdu_head::<2, BYTES>(self.arena, frame);
        head[1] |= RETRY;
        self.laid.reown(frame);
    }
}

impl<'p, 'm> FreeAir<Record> for PortFree<'p, 'm> {
    type Frame = Laid;
    type OnAir = PortOnAir<'p, 'm>;

    fn send_single(self, first: (Laid, Record)) -> PortOnAir<'p, 'm> {
        self.send_aggregate(first, core::iter::empty())
    }

    /// TRIAL: the singles' run sends no aggregate; the aggregate's program
    /// comes with its own run (tasks/701 bdb4b86e (a)).
    fn send_aggregate(
        self,
        first: (Laid, Record),
        rest: impl Iterator<Item = (Laid, Record)>,
    ) -> PortOnAir<'p, 'm> {
        let Self {
            free,
            lanes,
            arena,
            mac,
            program,
        } = self;
        let on_air = free.send(
            mac,
            lanes,
            arena,
            program,
            TxPublication::default(),
            TxFrames { first, rest },
        );
        PortOnAir {
            on_air,
            lanes,
            arena,
            mac,
            program,
        }
    }
}

impl<'p, 'm> OnAirChain<Record> for PortOnAir<'p, 'm> {
    type Ended = PortEnded<'p, 'm>;

    fn first(&self) -> Record {
        self.on_air.first()
    }

    fn ended(self) -> Result<PortEnded<'p, 'm>, Self> {
        let Self {
            on_air,
            lanes,
            arena,
            mac,
            program,
        } = self;
        match on_air.ended(mac) {
            Ok((ended, _)) => Ok(PortEnded {
                ended,
                lanes,
                arena,
                mac,
                program,
            }),
            Err(on_air) => Err(Self {
                on_air,
                lanes,
                arena,
                mac,
                program,
            }),
        }
    }
}

impl<'p, 'm> EndedChain<Record> for PortEnded<'p, 'm> {
    type Frame = Laid;
    type Free = PortFree<'p, 'm>;

    fn first(&self) -> Record {
        self.ended.first()
    }

    fn settle(self, each: impl FnMut(Laid, Record)) -> Result<PortFree<'p, 'm>, Self> {
        let Self {
            ended,
            lanes,
            arena,
            mac,
            program,
        } = self;
        match ended.settle(mac, lanes, arena, each) {
            Ok(free) => Ok(PortFree {
                free,
                lanes,
                arena,
                mac,
                program,
            }),
            Err((_, ended)) => Err(Self {
                ended,
                lanes,
                arena,
                mac,
                program,
            }),
        }
    }
}

/// What the frames of a burst came to.
pub(super) struct Burst {
    /// Sends that ended: every single, the kept frame's second included.
    pub(super) ended: u16,
    pub(super) acknowledged: u16,
    pub(super) reclaimed: u16,
    /// The delivered frames whose descriptor's control word still read
    /// `TX_OWNED` when they came back.
    pub(super) owned_after_end: u16,
    /// Frames kept and put back for another send with Retry.
    pub(super) retried: u16,
    /// Frames withdrawn from the book before they were sent.
    pub(super) withdrawn: u16,
    /// Frames kept whose own slot held a younger frame: zero by the fill's
    /// rule.
    pub(super) no_room: u16,
}

/// `frames` non-QoS Data frames of `length` octets to `addresses.receiver`
/// through the book: filled while a buffer is free and the book takes it,
/// the oldest sent as a single, its end awaited and settled before the
/// next; a frame's body after its header each byte its offset's low byte.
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
        retried: 0,
        withdrawn: 0,
        no_room: 0,
    };
    let program = MacTxProgram::Legacy(
        MacLegacyTxProgram::new(transmit::parameters(length, air, TIMEOUT))
            .ok_or((phase::SEND, 1))?,
    );
    let mut offered = 0_u16;
    loop {
        fill(
            held,
            access,
            program,
            addresses,
            length,
            sequence,
            frames,
            &mut offered,
        )?;
        let withdraw = held
            .book
            .waiting()
            .find(|record| record.msdu == WITHDRAWN)
            .map(|record| record.slot);
        if burst.withdrawn == 0
            && let Some(at) = withdraw
            && let Some((_, laid)) = held.book.withdraw(at)
        {
            burst.withdrawn = 1;
            let _kept = held.free.push(laid.into_handle());
        }
        let published = {
            let Held {
                device,
                lanes,
                arena,
                book,
                ..
            } = &mut *held;
            let mut mac = access.wifi_mac_hal();
            let mut port = Port {
                device,
                lanes,
                arena,
                mac: &mut mac,
                program,
            };
            book::publish_single(&mut port, book)
        };
        match published {
            Published::Single => {}
            Published::Nothing => return Ok(burst),
            Published::Aggregate(_) | Published::Busy => return Err((phase::SEND, 2)),
        }
        match end(held, access, timer).await? {
            Some(status) => {
                burst.ended = burst.ended.saturating_add(1);
                if status == 0 {
                    burst.acknowledged = burst.acknowledged.saturating_add(1);
                }
                settle(held, access, program, &mut burst)?;
            }
            None => burst.reclaimed = burst.reclaimed.saturating_add(1),
        }
    }
}

/// Frames laid out and filled into the book while a buffer is free, the
/// burst has frames left and the book takes them.
#[expect(
    clippy::too_many_arguments,
    reason = "TRIAL: the probe's burst over the queue device"
)]
fn fill(
    held: &mut Held,
    access: &mut RadioAccess,
    program: MacTxProgram,
    addresses: Addresses,
    length: usize,
    sequence: &mut u16,
    frames: u16,
    offered: &mut u16,
) -> Result<(), Failure> {
    while *offered < frames {
        let Some(handle) = held.free.pop() else {
            return Ok(());
        };
        let number = super::next(sequence);
        let laid = lay(held, handle, addresses, length, number)?;
        let Held {
            device,
            lanes,
            arena,
            free,
            book,
            ..
        } = &mut *held;
        let mut mac = access.wifi_mac_hal();
        let mut port = Port {
            device,
            lanes,
            arena,
            mac: &mut mac,
            program,
        };
        match book.fill(&mut port, *offered, number, laid) {
            Filled::Waits(_) => *offered = offered.saturating_add(1),
            Filled::Full(laid) | Filled::OnAir(laid) => {
                let _kept = free.push(laid.into_handle());
                return Ok(());
            }
        }
    }
    Ok(())
}

/// A frame of `length` octets laid out in `handle`'s buffer with the
/// sequence number `number`.
fn lay(
    held: &mut Held,
    mut handle: Handle<SenderTx>,
    addresses: Addresses,
    length: usize,
    number: u16,
) -> Result<Laid, Failure> {
    /// Where the MPDU begins in its buffer: after the metadata entry.
    const MPDU_AT: usize = 8;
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
    match held.lanes.lay(
        &held.arena,
        handle,
        mpdu,
        TxEntry::default(),
        TxCapacity::Minimal,
    ) {
        Ok(laid) => Ok(laid),
        Err(refused) => {
            let _kept = held.free.push(refused.handle);
            Err((phase::PREPARE, 7))
        }
    }
}

/// The chain's end awaited for at most [`COMPLETION_MS`]: its completion's
/// status, the chain left ended for the book's settlement. Past the bound
/// the queue is aborted: `None` when that released the chain, its frames
/// back to the free.
async fn end(
    held: &mut Held,
    access: &mut RadioAccess,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Option<u32>, Failure> {
    let deadline = timer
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
                if timer.now() < deadline {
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
            TxAirNow::Ended(_, observation) => return Ok(Some(u32::from(observation.status()))),
            TxAirNow::Free(_) => return Err((phase::END, 3)),
        }
    }
}

/// The ended chain settled through the book: [`KEPT`] kept once and put
/// back for another send with Retry, every other frame delivered, its
/// control word read, its buffer free.
fn settle(
    held: &mut Held,
    access: &mut RadioAccess,
    program: MacTxProgram,
    burst: &mut Burst,
) -> Result<(), Failure> {
    let Held {
        device,
        lanes,
        arena,
        free,
        book,
        ..
    } = &mut *held;
    let laid_access = lanes.laid_access();
    let mut mac = access.wifi_mac_hal();
    let mut port = Port {
        device,
        lanes,
        arena,
        mac: &mut mac,
        program,
    };
    let mut retried = burst.retried;
    let mut no_room = 0_u16;
    let mut owned = 0_u16;
    let settled = book::settle(
        &mut port,
        book,
        |record| {
            if record.msdu == KEPT && retried == 0 {
                retried = 1;
                return false;
            }
            true
        },
        |_, outcome| {
            if outcome == Outcome::NoRoom {
                no_room = no_room.saturating_add(1);
            }
        },
        |laid| {
            // What the MAC left in the frame's control word after its
            // completion, read before the frame goes back to the free.
            if laid_access.control_word(&laid).tx_owned() {
                owned = owned.saturating_add(1);
            }
            let _kept = free.push(laid.into_handle());
        },
    );
    burst.retried = retried;
    burst.no_room = burst.no_room.saturating_add(no_room);
    burst.owned_after_end = burst.owned_after_end.saturating_add(owned);
    match settled {
        Settled::Ended => Ok(()),
        Settled::Held => Err((phase::SETTLE, 1)),
        Settled::Idle | Settled::OnAir => Err((phase::SETTLE, 2)),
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
