//! TRIAL (tasks/701, the device step of ee04b44c in the form of 5c458f31
//! and ecff9932; feature `linked-chain`): the sender's frames to the
//! receiver through the book's port (`TxPort`) over the HAL's transmit
//! device on queue one. The buffers and their descriptors are one placed
//! value, claimed once; the book holds up to [`CHAIN`] laid frames, one a
//! buffer; they are sent as singles or, for [`service::To::Aggregated`],
//! all that wait as one HT A-MPDU, the end awaited and settled through
//! the port. The probe's policy is the engine's here: the frame [`KEPT`]
//! is kept once, whatever its status, and goes again with Retry; the
//! frame [`WITHDRAWN`] is withdrawn from the first set of waiting frames;
//! an aborted chain's frames leave their queue.
use super::transmit::{self, Addresses, Air, COMPLETION_MS, TIMEOUT};
use super::{Duration, Failure, Timer, wait_micros};
use core::mem::MaybeUninit;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::space::ChipDma;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxAborted, TxDevice, TxEnd, TxInstallation, TxPlace, TxPublication, TxQueueAir,
};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{Chip, MacTxProgram};
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{GuardInterval, HtChannelWidth};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::{
    Queue0, Queue1, Queue2, Queue3, TxIdle, TxQueues, TxStopReset,
};
use oer_chips_esp32s31_hal::system::owner::RadioAccess;
use oer_chips_esp32s31_hal::types::{
    MacHtMcs, MacHtProtectionSpacing, MacHtRate, MacHtTxFormat, MacHtTxParameters, MacHtTxProgram,
    MacInterface, MacLegacyRate, MacLegacyTxProgram, MacTxAbortCause, MacTxControlFrame,
    MacTxProtection, MacTxop,
};
use oer_chips_family_radio_ieee80211_transmit_book::{AirNow, Book, Chain, Device, OnAir, Port};
use oer_portable_bounded::{Index, Length};
use oer_portable_memory::Occupied;
use oer_protocols_ieee80211_contracts_port::trial::{
    Delivery, Joins, Ppdu, Published, Settlement, TxPort, Withdrawn,
};
use oer_protocols_ieee80211_wire::ampdu::length_after_append;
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
    /// Frames whose chain completed: the kept frame's second send included.
    pub(super) ended: u16,
    /// Frames whose chain completed with status 0.
    pub(super) acknowledged: u16,
    /// Chains that completed.
    pub(super) chains: u16,
    /// The last completion's status that was not 0; 0 if none.
    pub(super) status: u8,
    pub(super) reclaimed: u16,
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
    /// Frames that left the book.
    left: usize,
}

impl Settlement<Record> for Settled<'_> {
    fn frame(&mut self, record: &Record) -> Delivery {
        if let TxEnd::Completed(observation) = self.end {
            self.burst.ended = self.burst.ended.saturating_add(1);
            if observation.status() == 0 {
                self.burst.acknowledged = self.burst.acknowledged.saturating_add(1);
            }
        }
        let delivery = match self.end {
            TxEnd::Aborted => {
                self.burst.reclaimed = self.burst.reclaimed.saturating_add(1);
                Delivery::Acknowledged
            }
            TxEnd::Completed(_) if record.msdu == KEPT && self.burst.retried == 0 => {
                self.burst.retried = 1;
                Delivery::Kept
            }
            TxEnd::Completed(_) => Delivery::Acknowledged,
        };
        if delivery == Delivery::Acknowledged {
            self.left = self.left.saturating_add(1);
        }
        delivery
    }

    fn retry(&mut self, _record: &Record, mpdu: &mut [u8]) {
        if !set_retry_bit(mpdu) {
            self.unmarked = true;
        }
    }

    fn done(&mut self, _record: Record) {}
}

/// What a burst sends: `frames` non-QoS Data frames of `length` octets
/// to `addresses.receiver` at `air`, as singles or as aggregates (`ppdu`).
pub(super) struct Wanted {
    pub(super) ppdu: Ppdu,
    pub(super) air: Air,
    pub(super) addresses: Addresses,
    pub(super) length: usize,
    pub(super) frames: u16,
}

/// The frames `wanted` through the port: laid while a buffer is free, the
/// oldest sent as a single or all that wait as one aggregate, its end
/// awaited and settled before the next; a frame's body after its header
/// each byte its offset's low byte.
pub(super) async fn burst(
    held: &mut Held,
    access: &mut RadioAccess,
    wanted: Wanted,
    sequence: &mut u16,
    timer: &(impl Timer + oer_portable_settle::SettleCounter),
) -> Result<Burst, Failure> {
    let Wanted {
        ppdu,
        air,
        addresses,
        length,
        frames,
    } = wanted;
    let mut burst = Burst {
        ended: 0,
        acknowledged: 0,
        chains: 0,
        status: 0,
        reclaimed: 0,
        retried: 0,
        withdrawn: 0,
    };
    let single = MacTxProgram::Legacy(
        MacLegacyTxProgram::new(transmit::parameters(length, air, TIMEOUT))
            .ok_or((phase::SEND, 1))?,
    );
    let mpdu = Length::<BYTES>::new(length).map_err(|_| (phase::PREPARE, 5))?;
    let mut offered = 0_u16;
    // The frames in the book: an aggregate's program names them all.
    let mut waiting = 0_usize;
    loop {
        while offered < frames {
            let number = super::next(sequence);
            let record = Record { msdu: offered };
            let laid = with_port(held, access, single, |port| {
                port.lay(QUEUE, record, |bytes| frame(bytes, addresses, mpdu, number))
            });
            if laid.is_err() {
                break;
            }
            offered = offered.saturating_add(1);
            waiting = waiting.saturating_add(1);
        }
        if burst.withdrawn == 0 {
            let withdrawn = with_port(held, access, single, |port| {
                TxPort::<_, _, _, _, BYTES>::withdraw(port, QUEUE, |record| {
                    record.msdu == WITHDRAWN
                })
            });
            if let Withdrawn::Taken(_) = withdrawn {
                burst.withdrawn = 1;
                waiting = waiting.saturating_sub(1);
            }
        }
        let program = match ppdu {
            Ppdu::Single => single,
            Ppdu::Aggregate if waiting == 0 => single,
            Ppdu::Aggregate => aggregate(length, air, waiting)?,
        };
        let published = with_port(held, access, program, |port| {
            TxPort::<_, _, _, _, BYTES>::publish(port, QUEUE, ppdu, |_| Joins::Yes)
        });
        match published {
            Published::Sent => {}
            Published::Nothing => return Ok(burst),
            Published::Busy => return Err((phase::SEND, 2)),
        }
        end(held, access, program, timer).await?;
        let mut observed = None;
        let settled = with_port(held, access, program, |port| {
            TxPort::<_, _, _, _, BYTES>::settle(port, HARDWARE, |_, end| {
                observed = Some(end);
                Settled {
                    end,
                    burst: &mut burst,
                    unmarked: false,
                    left: 0,
                }
            })
            .map(|settled| (settled.unmarked, settled.left))
        });
        match settled {
            Ok((false, left)) => waiting = waiting.saturating_sub(left),
            Ok((true, _)) => return Err((phase::SETTLE, 2)),
            Err(_) => return Err((phase::SETTLE, 1)),
        }
        if let Some(TxEnd::Completed(observation)) = observed {
            burst.chains = burst.chains.saturating_add(1);
            if observation.status() != 0 {
                burst.status = observation.status();
            }
        }
    }
}

/// The HT A-MPDU program of `count` frames of `length` octets at HT MCS 0,
/// 20 MHz, the normal guard interval, no empty delimiters, answered by the
/// peer's BlockAck if it gives one. Its length is the PSDUs' with their
/// delimiters and padding (`ppCalTxAMPDULength`, the wire's
/// [`length_after_append`]); its descriptor count is the frames'.
///
/// SOURCE: the legacy `HtAmpduTxConfig::pac_parameters` (tag
/// `legacy-wifi-2026-11-20`, `backend/src/mac/tx.rs`), which put
/// `HIL_OPEN_HT_AMPDU_DIRECT_2026_07_29` on the air; the rate's control
/// rate is its `vendor_control_rate` for MCS 0.
fn aggregate(length: usize, air: Air, count: usize) -> Result<MacTxProgram, Failure> {
    const FCS: u32 = 4;
    let psdu = u32::try_from(length)
        .ok()
        .and_then(|length| length.checked_add(FCS))
        .ok_or((phase::SEND, 3))?;
    let mut total = length_after_append(0, None, psdu).ok_or((phase::SEND, 3))?;
    for _ in 1..count {
        total = length_after_append(total, Some((psdu, 0)), psdu).ok_or((phase::SEND, 3))?;
    }
    let parameters = MacHtTxParameters {
        control: MacTxControlFrame {
            protection: MacTxProtection::None,
            rate: MacLegacyRate::Ofdm6M,
            power_primary: 0,
            power_alternate: 0,
        },
        rate: MacHtRate {
            mcs: MacHtMcs::Mcs0,
            guard_interval: GuardInterval::Normal,
            channel_width: HtChannelWidth::Mhz20,
        },
        format: MacHtTxFormat::Ampdu,
        length: u16::try_from(total).map_err(|_| (phase::SEND, 3))?,
        descriptor_count: u8::try_from(count).map_err(|_| (phase::SEND, 3))?,
        data_power_primary: air.power,
        data_power_alternate: air.power,
        protection_spacing: MacHtProtectionSpacing::Density0To4,
        timeout: TIMEOUT,
        scheduler_priority: 1,
        packet_priority: 1,
        priority_count: 1,
        aifsn: 2,
        contention_window: 0,
        interface: MacInterface::Station,
        hardware_key_selector: 0,
        txop: MacTxop::None,
    };
    MacHtTxProgram::new(parameters)
        .map(MacTxProgram::Ht)
        .ok_or((phase::SEND, 4))
}

/// How the queue's air stood at a look.
enum Now {
    Free,
    OnAir,
    Ended,
    /// The abort found no edge.
    NoEdge,
}

/// The chain's end awaited for at most [`COMPLETION_MS`], the chain left
/// ended for the settlement. Past the bound the chain on the air is
/// aborted once through its view: when the abort found it, it is ended;
/// when it found it on the air, its end is awaited as before.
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
        let past = timer.now() >= deadline;
        let abort = past && !aborted;
        let now = with_port(held, access, program, |port| {
            match Device::<CHAIN, BYTES, 1, Chain<QUEUES>>::air(&mut *port.device, HARDWARE) {
                AirNow::Free(_) => Now::Free,
                AirNow::Ended(_) => Now::Ended,
                AirNow::OnAir(on_air) => match on_air.ended() {
                    Ok(_) => Now::Ended,
                    Err(on_air) if abort => match on_air.abort(MacTxAbortCause::Forced, timer) {
                        TxAborted::Ended(_) => Now::Ended,
                        TxAborted::OnAir(_) => Now::OnAir,
                        TxAborted::NoEdge(_) => Now::NoEdge,
                    },
                    Err(_) => Now::OnAir,
                },
            }
        });
        aborted |= abort;
        match now {
            Now::Ended => return Ok(()),
            Now::Free => return Err((phase::END, 3)),
            Now::NoEdge => return Err((phase::END, 2)),
            Now::OnAir if !past || abort => wait_micros(timer, 50).await,
            Now::OnAir => return Err((phase::END, 1)),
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
