//! TRIAL (tasks/701, the device step of ee04b44c in the form of 5c458f31
//! and ecff9932; feature `linked-chain`): the sender's frames to the
//! receiver through the book's port (`TxPort`) over the HAL's transmit
//! device on queue one. The buffers and their descriptors are one placed
//! value, claimed once; the book holds up to [`CHAIN`] laid frames, one a
//! buffer; each is sent as a single, its end awaited and settled through
//! the port. The probe's policy is the engine's here: the frame [`KEPT`]
//! is kept once, whatever its status, and goes again with Retry; the
//! frame [`WITHDRAWN`] is withdrawn from the first set of waiting frames;
//! an aborted chain's frames leave their queue. Each completed frame's
//! whole descriptor control word is compared with the word written before
//! its start.
use super::transmit::{self, Addresses, Air, COMPLETION_MS, TIMEOUT};
use super::{Duration, Failure, Timer, wait_micros};
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxAborted, TxDevice, TxEnd, TxInstallation, TxPlace, TxPublication, TxQueueAir,
};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{Chip, MacTxProgram};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{
    Queue0, Queue1, Queue2, Queue3, TxIdle, TxQueues, TxStopReset,
};
use oer_chips_esp32s31_hal::system::owner::RadioAccess;
use oer_chips_esp32s31_hal::types::{MacLegacyTxProgram, MacTxAbortCause};
use oer_chips_family_radio_ieee80211_transmit_book::{AirNow, Book, Chain, Device, OnAir, Port};
use oer_portable_bounded::{Index, Length};
use oer_portable_memory::Occupied;
use oer_portable_mmio::LayoutWord;
use oer_protocols_ieee80211_contracts_port::trial::{
    Delivery, Joins, Ppdu, Published, Settlement, TxPort, Withdrawn,
};
use oer_protocols_ieee80211_wire::frame::set_retry_bit;

/// The frames that wait at most: the place's buffers.
pub(super) const CHAIN: usize = 3;
/// A buffer's room after its metadata entry: the longest frame and its
/// FCS.
const ROOM: usize = transmit::FRAME + 4;
/// The longest MPDU the book lays.
const BYTES: usize = transmit::FRAME;
/// The MSDU the probe keeps once and sends again with Retry.
pub(super) const KEPT: u16 = 1;
/// The MSDU the probe withdraws from the first set of waiting frames.
pub(super) const WITHDRAWN: u16 = 2;

type Place = TxPlace<CHAIN, ROOM>;
oer_chips_esp32s31_hal::dma_static! {
    static TX_CHAIN: Place = zeroed in block "case_c_sender_tx_chain";
}

/// The book's one logical queue, on the device's one hardware queue.
const QUEUES: usize = 1;
const QUEUE: Index<QUEUES> = Index::FIRST;
const HARDWARE: Index<1> = Index::FIRST;

/// A frame's record: the burst's MSDU number.
#[derive(Clone, Copy, Default)]
struct Record {
    msdu: u16,
}

type Installation = TxInstallation<CHAIN, ROOM>;
type QueueAir = TxQueueAir<Queue1, Chain<QUEUES>>;
type Dev<'a, 'm> = TxDevice<'a, 'm, Chip, Queue1, Chain<QUEUES>, CHAIN, ROOM>;
type ProbePort<'p, 'a, 'm> = Port<'p, Record, Dev<'a, 'm>, CHAIN, QUEUES, 1>;

static INSTALLATION_PLACE: static_cell::StaticCell<MaybeUninit<Installation>> =
    static_cell::StaticCell::new();
static AIR_PLACE: static_cell::StaticCell<MaybeUninit<QueueAir>> = static_cell::StaticCell::new();

/// The phases the linked chains' failures name.
mod phase {
    pub const PREPARE: u32 = 70;
    pub const SEND: u32 = 71;
    pub const END: u32 = 72;
    pub const SETTLE: u32 = 73;
}

/// The queues' rights of the run: queue one's in its air, the others
/// idle; the buffers and their descriptors in the installation; the
/// frames that wait, in the book.
pub(super) struct Held {
    zero: TxIdle<Queue0>,
    two: TxIdle<Queue2>,
    three: TxIdle<Queue3>,
    air: Occupied<'static, QueueAir>,
    installation: Occupied<'static, Installation>,
    book: Book<Record, CHAIN, QUEUES, 1>,
}

/// Queue one's air built on its idle right, the place claimed.
pub(super) fn hold(queues: TxQueues) -> Result<Held, Failure> {
    let TxQueues {
        zero,
        one,
        two,
        three,
    } = queues;
    let place = TX_CHAIN.take().ok_or((phase::PREPARE, 1))?;
    let into = INSTALLATION_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((phase::PREPARE, 2))?;
    let installation =
        Installation::claim::<ChipDma>(into, place).map_err(|_| (phase::PREPARE, 3))?;
    let into = AIR_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((phase::PREPARE, 4))?;
    Ok(Held {
        zero,
        two,
        three,
        air: QueueAir::build(into, one),
        installation,
        book: Book::new([HARDWARE; QUEUES]),
    })
}

/// The stop's transmit part: queue one's air taken down by the reset,
/// then the book emptied, every frame not sent; the rights retired.
pub(super) fn retire(held: Held, reset: TxStopReset) {
    let Held {
        zero,
        two,
        three,
        air,
        installation: _,
        mut book,
    } = held;
    let (_place, one, stopped) = QueueAir::stop(air, &reset);
    book.empty(&stopped, |_, _| {});
    let resets = reset.split();
    resets.zero.retire(zero);
    resets.one.retire(one);
    resets.two.retire(two);
    resets.three.retire(three);
}

/// `run` given the port: the book and queue one's device over the MAC,
/// lent for one step.
fn with_port<R>(
    held: &mut Held,
    access: &mut RadioAccess,
    program: MacTxProgram,
    run: impl FnOnce(&mut ProbePort<'_, '_, '_>) -> R,
) -> R {
    let Held {
        air,
        installation,
        book,
        ..
    } = held;
    let mut mac: WifiMacHal<'_> = access.wifi_mac_hal();
    let mut device = TxDevice {
        mac: &mut mac,
        installation,
        air,
        program,
        publication: TxPublication::default(),
    };
    let mut port = Port {
        book,
        device: &mut device,
    };
    run(&mut port)
}

/// What the frames of a burst came to.
pub(super) struct Burst {
    /// Sends that ended: every single, the kept frame's second included.
    pub(super) ended: u16,
    pub(super) acknowledged: u16,
    pub(super) reclaimed: u16,
    /// The completed frames whose descriptor control word read after the
    /// completion differs from the word written before the start.
    pub(super) changed_after_end: u16,
    /// The first such frame's words: written, read.
    pub(super) change: [u32; 2],
    /// Frames kept and put back for another send with Retry.
    pub(super) retried: u16,
    /// Frames withdrawn from the book before they were sent.
    pub(super) withdrawn: u16,
}

/// The probe's settlement of one ended chain: what the engine decides.
struct Settled<'b> {
    end: TxEnd,
    burst: &'b mut Burst,
    /// A kept frame whose bytes held no Frame Control.
    unmarked: bool,
}

impl Settlement<Record> for Settled<'_> {
    fn frame(&mut self, record: &Record) -> Delivery {
        match self.end {
            TxEnd::Aborted => {
                self.burst.reclaimed = self.burst.reclaimed.saturating_add(1);
                Delivery::Acknowledged
            }
            TxEnd::Completed(_) if record.msdu == KEPT && self.burst.retried == 0 => {
                self.burst.retried = 1;
                Delivery::Kept
            }
            TxEnd::Completed(_) => Delivery::Acknowledged,
        }
    }

    fn retry(&mut self, _record: &Record, mpdu: &mut [u8]) {
        if !set_retry_bit(mpdu) {
            self.unmarked = true;
        }
    }

    fn done(&mut self, _record: Record) {}
}

/// What a burst sends: `frames` non-QoS Data frames of `length` octets
/// to `addresses.receiver` at `air`.
pub(super) struct Wanted {
    pub(super) air: Air,
    pub(super) addresses: Addresses,
    pub(super) length: usize,
    pub(super) frames: u16,
}

/// The frames `wanted` through the port: laid while a buffer is free, the
/// oldest sent as a single, its end awaited and settled before the next;
/// a frame's body after its header each byte its offset's low byte.
pub(super) async fn burst(
    held: &mut Held,
    access: &mut RadioAccess,
    wanted: Wanted,
    sequence: &mut u16,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Burst, Failure> {
    let Wanted {
        air,
        addresses,
        length,
        frames,
    } = wanted;
    let mut burst = Burst {
        ended: 0,
        acknowledged: 0,
        reclaimed: 0,
        changed_after_end: 0,
        change: [0; 2],
        retried: 0,
        withdrawn: 0,
    };
    let program = MacTxProgram::Legacy(
        MacLegacyTxProgram::new(transmit::parameters(length, air, TIMEOUT))
            .ok_or((phase::SEND, 1))?,
    );
    let mpdu = Length::<BYTES>::new(length).map_err(|_| (phase::PREPARE, 5))?;
    let mut offered = 0_u16;
    loop {
        while offered < frames {
            let number = super::next(sequence);
            let record = Record { msdu: offered };
            let laid = with_port(held, access, program, |port| {
                port.lay(QUEUE, record, |bytes| frame(bytes, addresses, mpdu, number))
            });
            if laid.is_err() {
                break;
            }
            offered = offered.saturating_add(1);
        }
        if burst.withdrawn == 0 {
            let withdrawn = with_port(held, access, program, |port| {
                TxPort::<_, _, _, _, BYTES>::withdraw(port, QUEUE, |record| {
                    record.msdu == WITHDRAWN
                })
            });
            if let Withdrawn::Taken(_) = withdrawn {
                burst.withdrawn = 1;
            }
        }
        let written = words(&held.installation);
        let published = with_port(held, access, program, |port| {
            TxPort::<_, _, _, _, BYTES>::publish(port, QUEUE, Ppdu::Single, |_| Joins::Yes)
        });
        match published {
            Published::Sent => {}
            Published::Nothing => return Ok(burst),
            Published::Busy => return Err((phase::SEND, 2)),
        }
        end(held, access, program, timer).await?;
        let read = words(&held.installation);
        let mut observed = None;
        let settled = with_port(held, access, program, |port| {
            TxPort::<_, _, _, _, BYTES>::settle(port, HARDWARE, |_, end| {
                observed = Some(end);
                Settled {
                    end,
                    burst: &mut burst,
                    unmarked: false,
                }
            })
            .map(|settled| settled.unmarked)
        });
        match settled {
            Ok(false) => {}
            Ok(true) => return Err((phase::SETTLE, 2)),
            Err(_) => return Err((phase::SETTLE, 1)),
        }
        if let Some(TxEnd::Completed(observation)) = observed {
            burst.ended = burst.ended.saturating_add(1);
            if observation.status() == 0 {
                burst.acknowledged = burst.acknowledged.saturating_add(1);
            }
            // A single's buffer is the one word the MAC may change; the
            // others it does not reach.
            for (before, after) in written.iter().zip(&read) {
                if before != after {
                    if burst.changed_after_end == 0 {
                        burst.change = [*before, *after];
                    }
                    burst.changed_after_end = burst.changed_after_end.saturating_add(1);
                }
            }
        }
    }
}

/// Every descriptor's control word, in buffer order.
fn words(installation: &Installation) -> [u32; CHAIN] {
    let mut words = [0; CHAIN];
    for (word, at) in words.iter_mut().zip(Index::<CHAIN>::every()) {
        *word = installation.control_word(at).word();
    }
    words
}

/// How the queue's air stood at a look.
enum Now {
    Free,
    OnAir,
    Ended,
}

/// The chain's end awaited for at most [`COMPLETION_MS`], the chain left
/// ended for the settlement. Past the bound the queue is aborted once:
/// when the abort found the chain, it is ended; when it found it on the
/// air, its end is awaited as before.
async fn end(
    held: &mut Held,
    access: &mut RadioAccess,
    program: MacTxProgram,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<(), Failure> {
    let deadline = timer
        .now()
        .checked_add(Duration::from_millis(COMPLETION_MS))
        .ok_or((phase::END, 0))?;
    let mut aborted = false;
    loop {
        let now = with_port(held, access, program, |port| {
            match Device::<CHAIN, BYTES, 1, Chain<QUEUES>>::air(&mut *port.device, HARDWARE) {
                AirNow::Free(_) => Now::Free,
                AirNow::Ended(_) => Now::Ended,
                AirNow::OnAir(on_air) => match on_air.ended() {
                    Ok(_) => Now::Ended,
                    Err(_) => Now::OnAir,
                },
            }
        });
        match now {
            Now::Ended => return Ok(()),
            Now::Free => return Err((phase::END, 3)),
            Now::OnAir if timer.now() < deadline => wait_micros(timer, 50).await,
            Now::OnAir if aborted => return Err((phase::END, 1)),
            Now::OnAir => {
                aborted = true;
                let found = with_port(held, access, program, |port| {
                    port.device.abort(MacTxAbortCause::Forced, timer)
                });
                match found {
                    TxAborted::Ended | TxAborted::OnAir => {}
                    TxAborted::NoEdge => return Err((phase::END, 2)),
                    TxAborted::NotOnAir => return Err((phase::END, 4)),
                }
            }
        }
    }
}

/// A frame of `length` octets in `bytes` with the sequence number
/// `number`: its header, then each byte its offset's low byte.
fn frame(
    bytes: &mut [u8],
    addresses: Addresses,
    length: Length<BYTES>,
    number: u16,
) -> Length<BYTES> {
    let header = header(addresses, number);
    for (offset, cell) in bytes.iter_mut().take(length.get()).enumerate() {
        let [low, ..] = offset.to_le_bytes();
        *cell = header.get(offset).copied().unwrap_or(low);
    }
    length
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
