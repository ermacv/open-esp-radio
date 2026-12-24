//! The sender's transmit half: frames of case C, of cell E, the host's
//! singles and bursts, and the keyed check, each laid in the book (`Book`)
//! and sent
//! through the port's device (`TxDevice`) on hardware queue zero, one
//! frame at a time, its end awaited and settled through the port.
//!
//! The probe is its own engine here: its contention is AIFSN 2 with no
//! backoff drawn, as the probe's frames always went; its lifetime is
//! [`LIFETIME_TU`], past which the hardware's timeout ends a frame the air
//! did not take. The book's records and the publications' plans are the
//! data plane's, so that a stream (`stream`) goes through the same book and
//! device. After every settlement of the keyed check each buffer's every
//! byte is compared with what was laid there: the MAC only reads a transmit
//! buffer, and a byte it changed is counted and the first named.
use super::installed::ProbeRadio;
use super::rates::{Caps, air};
use super::{Duration, Failure, Timer, service, wait_micros};
use crate::radio::Sources;
use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_ip_espressif_wifi_mac_block::{
    MacTxPowerCode, MacTxQueueIndex, MacTxQueueOwnership, TX_TAIL_BYTES,
};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::Length;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::owner::Station;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Backoff, BackoffDraw, ByCategory, Contention, Delivery, EdcaParameterSet, FrameRoom,
    IndeterminateCause, Joins, Laying, PhyRate, Ppdu, Protection, Publish, Published, RadioPort,
    RemainingLifetime, Sent, Settlement, SingleEnd, SingleOutcome, SingleResponse, SupportedEdca,
    TxOutcome, TxPort, TxResponse, TxStage,
};
use oer_protocols_ieee80211_core_datapath::queues::QueueId;
use oer_protocols_ieee80211_core_datapath::record;
use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;
use oer_protocols_ieee80211_wire::frame::set_retry_bit;
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{
    NoDenial, TX_QUEUES, TxAir, TxAnomaly, TxDevice, TxIndication, TxLaid, TxLink, TxSent,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{OpenMac, ResetMac};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::{
    TX_ENTRY_BYTES, TxInstallation, TxPlace, TxRoom, TxRoomBytes,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::query_tx_power_table;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Chip;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::tx_queue::MacTransmit;
use oer_soc_espressif_esp32s31_hal::types::{
    MacCcmpKeyIdentity, MacCryptoInterface, MacKeyInstallOutcome, MacSppMode,
};
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Book, Chain, Port};
use service::Rate;

/// Case C's longest frame: the provenance series' 1 500.
pub(super) const FRAME: usize = 1_500;
/// A buffer's octets: a protected QoS Data MPDU of Ethernet's 1 500 octets
/// before its MIC (a header of 26, the CCMP header's 8, LLC/SNAP's 8, the
/// payload), and two more to whole words, which the HAL's buffer checks.
pub(super) const BYTES: usize = 26 + 8 + 8 + FRAME + 2;
/// The buffers: a stream's longest aggregate. The other frames are laid one
/// at a time.
pub(super) const BUFFERS: usize = if cfg!(feature = "buffers-64") { 64 } else { 8 };
/// The most frames a stream's aggregate goes with: every buffer.
pub(super) const MOST_SUBFRAMES: u16 = BUFFERS as u16;
/// The time a frame has to leave, in TU: past it the hardware's timeout
/// ends a frame the air did not take, and the burst goes on.
const LIFETIME_TU: u16 = 20;
/// How long a frame's settlement is awaited: its lifetime and as much
/// again for its end to be read.
pub(super) const BOUND_MS: u32 = 2 * LIFETIME_TU as u32 + 1;
/// The user priority every frame goes in, but a stream's.
const PRIORITY: WmmUserPriority = WmmUserPriority::UP0;
/// Its access category.
const CATEGORY: WmmAccessCategory = PRIORITY.access_category();
/// The transmit queue every frame goes on: every category's.
pub(super) const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Zero;

/// The standard's contention with a lifetime of `TU` in every category.
pub(super) const fn edca<const TU: u16>() -> SupportedEdca<Caps> {
    const {
        let lifetimes = ByCategory {
            best_effort: TimeUnits::new(TU),
            background: TimeUnits::new(TU),
            video: TimeUnits::new(TU),
            voice: TimeUnits::new(TU),
        };
        match SupportedEdca::new(EdcaParameterSet::from_time_units(
            WmmParameterSet::STANDARD_DEFAULT,
            lifetimes,
        )) {
            Some(edca) => edca,
            None => panic!("the probe's EDCA set fits its capabilities"),
        }
    }
}
/// The contention of every frame but a stream's.
const EDCA: SupportedEdca<Caps> = edca::<LIFETIME_TU>();
/// Every frame's contention: AIFSN 2, no backoff drawn.
const CONTENTION: Contention<Caps> = Contention {
    aifsn: U8::constant::<2>(),
    backoff: Backoff::draw(EDCA.least(CATEGORY), BackoffDraw(0)),
};
/// Every frame's lifetime: a frame is laid and started at once.
const LIFETIME: RemainingLifetime = EDCA.remaining(CATEGORY, Duration::ZERO);

/// The phases the transmit half's failures name.
pub(super) mod tx_phase {
    pub const PLACE: u32 = 30;
    pub const FRAME: u32 = 32;
    pub const START: u32 = 33;
    pub const END: u32 = 34;
    pub const KEY: u32 = 36;
    /// A stream's step: 1, its MSDU's place; 2, an MSDU refused; 3, a
    /// withdrawal with nothing waiting; 4, a publication that sent nothing
    /// of what waits; 5, nothing taken with nothing waiting.
    pub const STREAM: u32 = 37;
}

/// A frame's plan: its rate and the response it solicits.
#[derive(Clone, Copy)]
pub(super) struct Plan {
    rate: Rate,
    response: TxResponse,
}

/// Whether the settlement keeps a frame once and sends it again.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Keep {
    /// It leaves at its first end.
    #[default]
    Never,
    /// It stays at its first end, marked Retry, and leaves at its second.
    Once,
}

/// A frame's record in the book: the data plane's.
pub(super) type Record = record::Frame;
/// The plans of the book's publications: the data plane's.
pub(super) type SinglePlan<'id> = record::SinglePlan<'id, Caps>;
/// An aggregate's.
pub(super) type AggregatePlan<'id> = record::AggregatePlan<'id, Caps>;

/// The one told of an anomaly: the count of its raises.
#[derive(Default)]
pub(super) struct Raised(u32);

impl TxIndication for Raised {
    fn raise(&mut self) {
        self.0 = self.0.saturating_add(1);
    }
}

/// One frame's publication: its plan, alone.
struct Publication<'id>(SinglePlan<'id>);

impl<'id> Publish<Record, SinglePlan<'id>, AggregatePlan<'id>, Caps> for Publication<'id> {
    fn first(
        &mut self,
        _head: &Record,
        _next: Option<&Record>,
    ) -> Option<Ppdu<SinglePlan<'id>, AggregatePlan<'id>>> {
        Some(Ppdu::Single(self.0))
    }

    fn joins(&mut self, _next: &Record) -> Joins {
        Joins::No
    }

    fn contention(&mut self) -> Contention<Caps> {
        CONTENTION
    }

    fn lifetime<'r>(
        &mut self,
        _head: &'r Record,
        _rest: impl Iterator<Item = &'r Record>,
    ) -> RemainingLifetime
    where
        Record: 'r,
    {
        LIFETIME
    }
}

type Installation = TxInstallation<BUFFERS, BYTES>;
/// The device's place: the plans it holds are of the installation `'id`.
pub(super) type Air<'id> = TxAir<'id, Caps, Chain<Queue>>;
/// The book's queues are the engine's: a TID each.
type Queue = QueueId<1>;
const TX_LISTS: usize = Queue::COUNT;
/// The queue every frame waits in, but a stream's.
const LIST: Queue = QueueId::of_tid(PRIORITY);
type TxBook =
    Book<Queue, Record, TxRoom<BUFFERS, BYTES>, TxLaid<BYTES>, BUFFERS, TX_QUEUES, TX_LISTS>;
type Device<'a, 'm, 'id, K> =
    TxDevice<'a, 'm, 'id, Chip, Caps, K, Raised, Chain<Queue>, BUFFERS, BYTES>;
/// The book and the device, lent together for a call.
pub(super) type ProbePort<'p, 'a, 'm, 'id, K> =
    Port<'p, Queue, Record, Device<'a, 'm, 'id, K>, BUFFERS, TX_QUEUES, TX_LISTS>;

oer_soc_espressif_esp32s31_hal::dma_static! {
    static TX_PLACE: TxPlace<BUFFERS, BYTES> = zeroed in block "case_c_sender_tx";
}
static INSTALLATION_PLACE: static_cell::StaticCell<MaybeUninit<Installation>> =
    static_cell::StaticCell::new();
static BOOK_PLACE: static_cell::StaticCell<MaybeUninit<TxBook>> = static_cell::StaticCell::new();
static POWERS: static_cell::StaticCell<TxPowerTable> = static_cell::StaticCell::new();
static LAID: static_cell::ConstStaticCell<Laid> = static_cell::ConstStaticCell::new(Laid(
    [const {
        Bytes {
            entry: [0; TX_ENTRY_BYTES],
            mpdu: [0; BYTES],
            tail: [0; TX_TAIL_BYTES],
        }
    }; BUFFERS],
));

/// A buffer's bytes as the probe laid them.
struct Bytes {
    entry: [u8; TX_ENTRY_BYTES],
    mpdu: [u8; BYTES],
    tail: [u8; TX_TAIL_BYTES],
}

/// Every buffer's bytes as the probe laid them, compared after each
/// settlement.
struct Laid([Bytes; BUFFERS]);

/// What the comparisons found, in all.
#[derive(Clone, Copy, Default)]
struct Changes {
    /// The bytes found changed.
    bytes: u32,
    /// The first of them.
    first: Option<service::ChangedByte>,
    /// The Retry bits the probe's own rewrite set, which are no change.
    retries: u16,
}

impl Laid {
    /// Copy every buffer's bytes as they lie. The book has each buffer's room: the
    /// probe lends none past one call.
    fn take(&mut self, installation: &Installation, book: &TxBook) {
        for (at, copy) in Index::<BUFFERS>::every().into_iter().zip(&mut self.0) {
            let Some(room) = book.memory(at) else {
                continue;
            };
            let entry = installation.entry(at);
            let TxRoomBytes { mpdu, tail } = room.bytes();
            copy.entry = *entry;
            copy.mpdu = *mpdu;
            copy.tail = *tail;
        }
    }

    /// Compare every buffer's bytes with the copy, then copy them anew: a
    /// change is counted once. A frame `kept` was rewritten by the probe:
    /// its Retry bit (Frame Control's second octet, IEEE 802.11-2020
    /// 9.2.4.1.6) is no change.
    fn compare(
        &mut self,
        (installation, book): (&Installation, &TxBook),
        frame: u16,
        kept: Keep,
        into: &mut Changes,
    ) {
        for (at, copy) in Index::<BUFFERS>::every().into_iter().zip(&self.0) {
            let Some(room) = book.memory(at) else {
                continue;
            };
            let entry = installation.entry(at);
            let TxRoomBytes { mpdu, tail } = room.bytes();
            // The whole buffer compared at once first: a walk byte by byte
            // is for a buffer that changed.
            if entry == &copy.entry && mpdu == &copy.mpdu && tail == &copy.tail {
                continue;
            }
            let found = entry.iter().chain(mpdu).chain(tail);
            let laid = copy.entry.iter().chain(&copy.mpdu).chain(&copy.tail);
            for (offset, (&found, &laid)) in found.zip(laid).enumerate() {
                if found == laid {
                    continue;
                }
                if kept == Keep::Once && offset == TX_ENTRY_BYTES + 1 && found == laid | 0x08 {
                    into.retries = into.retries.saturating_add(1);
                    continue;
                }
                into.bytes = into.bytes.saturating_add(1);
                if into.first.is_none() {
                    into.first = Some(service::ChangedByte {
                        frame,
                        buffer: u8::try_from(at.get()).unwrap_or(u8::MAX),
                        offset: u16::try_from(offset).unwrap_or(u16::MAX),
                        laid,
                        found,
                    });
                }
            }
        }
        self.take(installation, book);
    }
}

/// How a frame's cipher is laid.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Cipher {
    /// Open, or sealed before it was laid: no MIC appended.
    Open,
    /// Sealed by the MAC with key entry zero's key: its MIC appended.
    Ccmp128,
}

/// Whether a frame's settlement compares the buffers with what was laid:
/// the keyed check's do; the rounds, the singles and the bursts, whose
/// answers name no byte, go at the path's own pace.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Compared {
    Yes,
    No,
}

/// One frame as the probe sends it.
#[derive(Clone, Copy)]
struct Frame {
    /// Its number in its series, for the comparisons.
    number: u16,
    /// Its MPDU's octets, before any MIC the MAC appends.
    length: usize,
    /// How its cipher is laid.
    cipher: Cipher,
    /// Its plan.
    plan: Plan,
    /// Whether it is kept once.
    keep: Keep,
    /// Whether the buffers are compared after its settlements.
    bytes: Compared,
}

/// What one frame's attempts ended in: the first's end and, for a frame
/// kept once, the second's.
#[derive(Clone, Copy)]
struct Ended {
    first: service::FrameEnd,
    again: Option<service::FrameEnd>,
}

/// The transmit half, held for the run: the installation, the device's
/// place, the book, the power table and the copy of what was laid.
pub(super) struct Sender<'p, 'id> {
    /// The installation's port: the plans' rates are its.
    pub(super) radio: ProbeRadio<'id>,
    installation: Occupied<'static, Installation>,
    air: Occupied<'p, Air<'id>>,
    book: &'static mut TxBook,
    powers: &'static TxPowerTable,
    laid: &'static mut Laid,
    raised: Raised,
    /// What the comparisons found since the last [`Sender::changes`].
    changes: Changes,
}

/// The transmit half's memory and its power table, claimed before the MAC
/// starts, so that nothing after the start can fail.
pub(super) struct Claimed {
    installation: Occupied<'static, Installation>,
    book: &'static mut TxBook,
    powers: &'static TxPowerTable,
    laid: &'static mut Laid,
}

/// Claim the transmit half's places and the power table the PHY's profile
/// gives (the one the MAC's cold start writes); every buffer's bytes copied.
pub(super) fn claim(sources: &mut Sources) -> Result<Claimed, Failure> {
    let place = TX_PLACE.take().ok_or((tx_phase::PLACE, 1))?;
    let into = INSTALLATION_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((tx_phase::PLACE, 2))?;
    let book = BOOK_PLACE
        .try_init(MaybeUninit::uninit())
        .ok_or((tx_phase::PLACE, 5))?;
    let queue = Index::FIRST;
    let book = Book::place(
        book,
        ByCategory {
            best_effort: queue,
            background: queue,
            video: queue,
            voice: queue,
        },
    );
    let installation = Installation::claim(into, place, |room| book.give(room.buffer(), room));
    let powers = POWERS
        .try_init(query_tx_power_table(sources))
        .ok_or((tx_phase::PLACE, 6))?;
    let laid = LAID.try_take().ok_or((tx_phase::PLACE, 7))?;
    laid.take(&installation, book);
    Ok(Claimed {
        installation,
        book,
        powers,
        laid,
    })
}

/// The transmit half of one opening of the MAC. The device's place is `air`,
/// the caller's.
pub(super) fn begin<'p, 'id>(
    claimed: Claimed,
    radio: ProbeRadio<'id>,
    air: &'p mut MaybeUninit<Air<'id>>,
) -> Sender<'p, 'id> {
    let Claimed {
        installation,
        book,
        powers,
        laid,
    } = claimed;
    let air = Air::build(air);
    Sender {
        radio,
        installation,
        air,
        book,
        powers,
        laid,
        raised: Raised::default(),
        changes: Changes::default(),
    }
}

impl<'id> Sender<'_, 'id> {
    /// `f` with the port: the book and the device, lent for the call.
    pub(super) fn with_port<K: SettleCounter, T>(
        &mut self,
        mut mac: MacTransmit<'_, Chip>,
        counter: &K,
        f: impl FnOnce(&mut ProbePort<'_, '_, '_, 'id, K>) -> T,
    ) -> T {
        let mut device = TxDevice {
            mac: &mut mac,
            installation: &mut self.installation,
            air: &mut self.air,
            powers: self.powers,
            counter,
            indication: &mut self.raised,
        };
        f(&mut Port {
            book: &mut *self.book,
            device: &mut device,
        })
    }

    /// The frame `frame` describes, each octet `byte(offset)`, laid and
    /// sent, each attempt awaited and settled; a frame kept once goes
    /// twice.
    async fn send(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        frame: Frame,
        byte: impl Fn(usize) -> u8,
    ) -> Result<Ended, Failure> {
        let Frame {
            number: frame,
            length,
            cipher,
            plan,
            keep,
            bytes,
        } = frame;
        let stage = TxStage {
            rate: self
                .radio
                .rate(PhyRate::Legacy(air(plan.rate)))
                .ok_or((tx_phase::FRAME, 2))?
                // No frame of the probe's own is HE's.
                .in_bss(BssColor::ZERO),
            protection: Protection::None,
            response: plan.response,
        };
        let length = Length::<BYTES>::new(length).map_err(|_| (tx_phase::FRAME, 0))?;
        let laid = self.with_port(access.transmit(), timer, |port| {
            // The probe writes the whole MPDU as a payload, behind no front.
            let mut room = port
                .lend(LIST, Length::ZERO)
                .map_err(|_| (tx_phase::FRAME, 1))?;
            for (offset, cell) in room.octets().iter_mut().take(length.get()).enumerate() {
                *cell = byte(offset);
            }
            port.lay::<Station, ()>(room, |_, _| {
                Ok(Laying {
                    link: match cipher {
                        Cipher::Open => &TxLink::OPEN,
                        Cipher::Ccmp128 => &TxLink::CCMP128,
                    },
                    // The probe's own frames read no record.
                    record: Record::default(),
                    length,
                })
            })
            .map_err(|_| (tx_phase::FRAME, 1))
        });
        laid?;
        if bytes == Compared::Yes {
            self.laid.take(&self.installation, self.book);
        }
        let first = self
            .attempt(access, timer, frame, (stage, keep, bytes))
            .await?;
        let again = match keep {
            Keep::Never => None,
            Keep::Once => Some(
                self.attempt(access, timer, frame, (stage, Keep::Never, bytes))
                    .await?,
            ),
        };
        Ok(Ended { first, again })
    }

    /// The frame at the queue's front published as `stage`, its end awaited
    /// for at most [`BOUND_MS`] and settled, kept as `keep` says, every
    /// buffer compared when `bytes` asks: its end.
    async fn attempt(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        frame: u16,
        (stage, keep, bytes): (SinglePlan<'id>, Keep, Compared),
    ) -> Result<service::FrameEnd, Failure> {
        match self.with_port(access.transmit(), timer, |port| {
            port.publish::<Caps>(LIST, &mut Publication(stage))
        }) {
            Published::Sent => {}
            Published::Nothing => return Err((tx_phase::START, 1)),
            Published::Busy => return Err((tx_phase::START, 2)),
            Published::Lost(_) => return Err((tx_phase::START, 3)),
        }
        let end = timer
            .now()
            .checked_add(Duration::from_millis(BOUND_MS))
            .ok_or((tx_phase::END, 0))?;
        loop {
            let settled = self.with_port(access.transmit(), timer, |port| {
                port.settle(|_, sent| Settling::new(sent, keep))
            });
            if let Some(settled) = settled {
                if bytes == Compared::Yes {
                    let lie = (&*self.installation, &*self.book);
                    self.laid.compare(lie, frame, keep, &mut self.changes);
                }
                // One frame was published: an aggregate is not its end.
                return settled.end.ok_or((tx_phase::END, 4));
            }
            if timer.now() >= end {
                return Err(self.unsettled());
            }
            wait_micros(timer, 50).await;
        }
    }

    /// The failure of a chain whose end did not come: its frames may still
    /// be the hardware's; the device's diagnostic, if it holds an anomaly,
    /// names it.
    pub(super) fn unsettled(&self) -> Failure {
        (
            tx_phase::END,
            match self.air.anomaly().map(|record| record.observed) {
                None => 1,
                Some(TxAnomaly::Completion(_)) => 2,
                Some(TxAnomaly::DetachStuck) => 3,
            },
        )
    }

    /// MEASURE (`tasks/754`, H): a sealed frame of `length` octets that lies at the floor of
    /// `handle`'s buffer goes out of there. The transmit buffer it is laid in holds 0xee alone.
    /// Answers its end, the buffer and whether the entry there is as it was written.
    pub(super) async fn from_where_it_lies(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        (arena, mut handle): (super::Arena<super::SenderRx, { super::BYTES }>, Received),
        (length, rate, number): (usize, Rate, u16),
    ) -> Result<(service::FrameEnd, Received, bool), Failure> {
        use oer_soc_espressif_esp32s31_hal::layouts::WifiTxDmaDescriptorBuffer;
        let stage = TxStage {
            rate: self
                .radio
                .rate(PhyRate::Legacy(air(rate)))
                .ok_or((tx_phase::FRAME, 2))?
                .in_bss(BssColor::ZERO),
            protection: Protection::None,
            response: TxResponse::Ack,
        };
        let length = Length::<BYTES>::new(length).map_err(|_| (tx_phase::FRAME, 0))?;
        let [low, high] = number.to_le_bytes();
        let mark = [0xee, 0x11, low, high];
        self.with_port(access.transmit(), timer, |port| {
            let mut room = port
                .lend(LIST, Length::ZERO)
                .map_err(|_| (tx_phase::FRAME, 1))?;
            for (offset, cell) in room.octets().iter_mut().enumerate() {
                *cell = mark.get(offset).copied().unwrap_or(0xee);
            }
            port.lay::<Station, ()>(room, |_, _| {
                Ok(Laying {
                    link: &TxLink::CCMP128,
                    record: Record::default(),
                    length,
                })
            })
            .map_err(|_| (tx_phase::FRAME, 1))
        })?;
        let laid = Index::<BUFFERS>::every()
            .into_iter()
            .find(|at| {
                self.book
                    .memory(*at)
                    .is_some_and(|room| room.bytes().mpdu.starts_with(&mark))
            })
            .ok_or((tx_phase::FRAME, 3))?;
        let entry = *self.installation.entry(laid);
        arena.write_entry(&mut handle, &entry);
        let (index, address) = arena.lend_entry(handle);
        let own = self
            .installation
            .aim(laid, WifiTxDmaDescriptorBuffer::ZERO.with_address(address));
        let ended = self
            .attempt(access, timer, number, (stage, Keep::Never, Compared::No))
            .await?;
        let same = *self.installation.entry(laid) == entry;
        self.installation.aim(laid, own);
        #[expect(
            unsafe_code,
            reason = "MEASURE: the transmit engine's end of a received buffer"
        )]
        // SAFETY: the chain ended and is settled, so the MAC reads the buffer no more, and the
        // receive ring let it go before the frame was laid; it was lent once, above.
        let released = unsafe {
            oer_portable_memory_dma::arena::Released::assume(
                index,
                oer_portable_memory_dma::arena::Span::FULL,
            )
        };
        Ok((ended, arena.reclaim(released), same))
    }

    /// MEASURE (`tasks/754`, H): one sealed QoS Data frame, its end.
    pub(super) async fn sealed(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        (length, rate): (usize, Rate),
        byte: impl Fn(usize) -> u8,
    ) -> Result<service::FrameEnd, Failure> {
        let frame = Frame {
            number: 0,
            length,
            cipher: Cipher::Ccmp128,
            plan: Plan {
                rate,
                response: TxResponse::Ack,
            },
            keep: Keep::Never,
            bytes: Compared::No,
        };
        Ok(self.send(access, timer, frame, byte).await?.first)
    }

    /// The anomalies the device raised since its start.
    pub(super) fn raised(&self) -> u32 {
        self.raised.0
    }

    /// What the comparisons found since the last call, taken.
    fn changes(&mut self) -> Changes {
        core::mem::take(&mut self.changes)
    }

    /// The transmit half's take-down at the MAC's reset: every chain the
    /// reset ended settled, what rests withdrawn.
    pub(super) fn retire(mut self, mac: &mut ResetMac, counter: &impl SettleCounter) {
        self.air.ended_by_reset(mac);
        self.with_port(mac.retiring(), counter, |port| {
            for _ in 0..BUFFERS {
                if port
                    .settle(|_, sent| Settling::new(sent, Keep::Never))
                    .is_none()
                {
                    break;
                }
            }
            for tid in WmmUserPriority::ALL {
                for _ in 0..BUFFERS {
                    if port.withdraw(QueueId::of_tid(tid)).is_none() {
                        break;
                    }
                }
            }
        });
        let Self { air, .. } = self;
        TxAir::retire(air, mac);
    }
}

/// A received buffer, held.
pub(super) type Received = oer_portable_memory_dma::arena::Handle<super::SenderRx>;

/// The probe's settlement of one frame's chain: a frame to keep once is
/// kept, marked Retry; every other leaves.
struct Settling {
    /// The frame's end; `None` for a chain that was an aggregate.
    end: Option<service::FrameEnd>,
    keep: Keep,
}

impl Settling {
    fn new(sent: TxSent<'_, Caps>, keep: Keep) -> Self {
        Self {
            end: match sent {
                Sent::Single { outcome, .. } => Some(end(outcome)),
                Sent::Aggregate { .. } => None,
            },
            keep,
        }
    }
}

impl Settlement<Record> for Settling {
    fn frame(&mut self, _record: &mut Record) -> Delivery {
        match self.keep {
            Keep::Never => Delivery::Leaves,
            Keep::Once => Delivery::Kept,
        }
    }

    /// The probe lends no buffer past one call: none is lost.
    fn lost(&mut self, _record: &mut Record) {}

    fn retry(&mut self, _record: &Record, mpdu: &mut [u8]) {
        if let Some(control) = mpdu.first_chunk_mut::<2>() {
            set_retry_bit(control);
        }
    }
}

/// A single's outcome in the service's words.
fn end<K>(outcome: SingleOutcome<K, NoDenial>) -> service::FrameEnd {
    match outcome {
        TxOutcome::Ended(SingleEnd::Delivered { response, .. }) => match response {
            SingleResponse::Unsolicited => service::FrameEnd::Sent,
            SingleResponse::Ack(_) | SingleResponse::BlockAck { .. } => {
                service::FrameEnd::Acknowledged
            }
        },
        TxOutcome::Ended(SingleEnd::AckTimeout(_)) => service::FrameEnd::AckTimeout,
        TxOutcome::Ended(SingleEnd::CtsTimeout(_)) => service::FrameEnd::CtsTimeout,
        TxOutcome::Ended(SingleEnd::ContentionLimit(_)) => service::FrameEnd::ContentionLimit,
        TxOutcome::Ended(SingleEnd::AirDenied { denial, .. }) => match denial {},
        TxOutcome::Expired { .. } => service::FrameEnd::Expired,
        TxOutcome::Withdrawn(_) => service::FrameEnd::Withdrawn,
        TxOutcome::Indeterminate(IndeterminateCause::HardwareTimeout) => {
            service::FrameEnd::HardwareTimeout
        }
        TxOutcome::Indeterminate(IndeterminateCause::KeyRefused) => service::FrameEnd::KeyRefused,
        TxOutcome::Indeterminate(IndeterminateCause::Aborted) => service::FrameEnd::Aborted,
    }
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

/// The CCMP header's octets (IEEE 802.11-2020 12.5.3.2).
const CCMP_HEADER: usize = 8;
/// The Protected Frame bit of Frame Control's second octet (9.2.4.1.9).
const PROTECTED: u8 = 0x40;

/// The non-QoS Data header of `data` (IEEE 802.11-2020 9.3.2.1): Frame
/// Control (type Data, subtype Data, Protected when `cipher` is CCMP),
/// Duration, the three addresses, Sequence Control (9.2.4.4: the sender's
/// frame number, fragment 0).
fn data_header(data: &Data, cipher: Cipher) -> [u8; 24] {
    let mut header = [0_u8; 24];
    header[0] = 0x08;
    if cipher == Cipher::Ccmp128 {
        header[1] = PROTECTED;
    }
    let [low, high] = data.sequence.wrapping_shl(4).to_le_bytes();
    header[22] = low;
    header[23] = high;
    for (cell, byte) in header[4..10].iter_mut().zip(data.addresses.receiver) {
        *cell = byte;
    }
    for (cell, byte) in header[10..16].iter_mut().zip(data.addresses.transmitter) {
        *cell = byte;
    }
    for (cell, byte) in header[16..22].iter_mut().zip(data.addresses.bssid) {
        *cell = byte;
    }
    header
}

/// The CCMP header of packet number `pn`, key 0, ExtIV (IEEE 802.11-2020
/// 12.5.3.2, Figure 12-16).
fn ccmp_header(pn: u64) -> [u8; CCMP_HEADER] {
    let [p0, p1, p2, p3, p4, p5, _, _] = pn.to_le_bytes();
    [p0, p1, 0, 0x20, p2, p3, p4, p5]
}

impl<'id> Sender<'_, 'id> {
    /// The frame `data` sent, awaited, its body each octet its offset's
    /// low byte: its end.
    pub(super) async fn single(
        &mut self,
        access: &mut OpenMac,
        data: Data,
        timer: &(impl Timer + SettleCounter),
    ) -> Result<service::FrameEnd, Failure> {
        let header = data_header(&data, Cipher::Open);
        let ended = self
            .send(
                access,
                timer,
                Frame {
                    number: 0,
                    length: data.length,
                    cipher: Cipher::Open,
                    plan: Plan {
                        rate: data.rate,
                        response: TxResponse::Ack,
                    },
                    keep: Keep::Never,
                    bytes: Compared::No,
                },
                |offset| header.get(offset).copied().unwrap_or(offset as u8),
            )
            .await?;
        Ok(ended.first)
    }

    /// A frame of `length` octets, each `byte(offset)`, built whole by the
    /// caller (case C's, or cell E's sealed in software), sent at 6 Mb/s,
    /// acknowledged by its receiver, awaited: its end.
    pub(super) async fn frame(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        length: usize,
        byte: impl Fn(usize) -> u8,
    ) -> Result<service::FrameEnd, Failure> {
        let ended = self
            .send(
                access,
                timer,
                Frame {
                    number: 0,
                    length,
                    cipher: Cipher::Open,
                    plan: Plan {
                        rate: Rate::Ofdm6M,
                        response: TxResponse::Ack,
                    },
                    keep: Keep::Never,
                    bytes: Compared::No,
                },
                byte,
            )
            .await?;
        Ok(ended.first)
    }

    /// The host's `octets`, sent once as `cipher` says.
    pub(super) async fn octets(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        request: &service::SendFrame,
        peer: [u8; 6],
    ) -> Result<service::FrameEnd, Failure> {
        let cipher = match request.cipher {
            service::FrameCipher::AsItIs => Cipher::Open,
            service::FrameCipher::EntryZero => {
                install_key(access, peer)?;
                Cipher::Ccmp128
            }
        };
        if !request.before.is_empty() {
            self.send(
                access,
                timer,
                Frame {
                    number: 0,
                    length: request.before.len(),
                    cipher: Cipher::Open,
                    plan: Plan {
                        rate: Rate::Ofdm6M,
                        response: TxResponse::None,
                    },
                    keep: Keep::Never,
                    bytes: Compared::No,
                },
                |offset| request.before.get(offset).copied().unwrap_or(0),
            )
            .await?;
        }
        let ended = self
            .send(
                access,
                timer,
                Frame {
                    number: 0,
                    length: request.octets.len(),
                    cipher,
                    plan: Plan {
                        rate: Rate::Ofdm6M,
                        response: match request.awaits {
                            service::FrameAwaits::Ack => TxResponse::Ack,
                            service::FrameAwaits::Nothing => TxResponse::None,
                        },
                    },
                    keep: Keep::Never,
                    bytes: Compared::No,
                },
                |offset| request.octets.get(offset).copied().unwrap_or(0),
            )
            .await;
        if cipher == Cipher::Ccmp128 {
            remove_key(access);
        }
        Ok(ended?.first)
    }

    /// The keyed check: the peer's pairwise key in
    /// key entry zero, then `frames` open frames of `data`'s shape and
    /// `frames` protected ones, each sealed by the MAC, alternately, the
    /// open first; every second protected frame kept once and sent again
    /// with Retry. The open frames select key entry zero too: they must
    /// leave in clear. The key is cleared at the end, also after a
    /// failure.
    pub(super) async fn keyed(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        data: Data,
        frames: u16,
        sequence: &mut u16,
    ) -> Result<service::KeyedSent, Failure> {
        install_key(access, data.addresses.receiver)?;
        let sent = self
            .keyed_frames(access, timer, data, frames, sequence)
            .await;
        remove_key(access);
        sent
    }

    /// The keyed check's frames, the key installed.
    async fn keyed_frames(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        mut data: Data,
        frames: u16,
        sequence: &mut u16,
    ) -> Result<service::KeyedSent, Failure> {
        let _before = self.changes();
        let mut open = service::KindEnds::default();
        let mut keyed = service::KindEnds::default();
        let plan = Plan {
            rate: data.rate,
            response: TxResponse::Ack,
        };
        let mut pn = 0_u64;
        for frame in 0..frames {
            data.sequence = super::next(sequence);
            let header = data_header(&data, Cipher::Open);
            let ended = self
                .send(
                    access,
                    timer,
                    Frame {
                        number: frame.saturating_mul(2),
                        length: data.length,
                        cipher: Cipher::Open,
                        plan,
                        keep: Keep::Never,
                        bytes: Compared::Yes,
                    },
                    |offset| header.get(offset).copied().unwrap_or(offset as u8),
                )
                .await?;
            count(&mut open, ended);
            data.sequence = super::next(sequence);
            pn = pn.saturating_add(1);
            let header = data_header(&data, Cipher::Ccmp128);
            let ccmp = ccmp_header(pn);
            let keep = if frame % 2 == 0 {
                Keep::Once
            } else {
                Keep::Never
            };
            let ended = self
                .send(
                    access,
                    timer,
                    Frame {
                        number: frame.saturating_mul(2).saturating_add(1),
                        length: data.length.saturating_add(CCMP_HEADER),
                        cipher: Cipher::Ccmp128,
                        plan,
                        keep,
                        bytes: Compared::Yes,
                    },
                    |offset| match offset.checked_sub(header.len()) {
                        None => header.get(offset).copied().unwrap_or(0),
                        Some(at) => ccmp
                            .get(at)
                            .copied()
                            .unwrap_or(offset.wrapping_sub(CCMP_HEADER) as u8),
                    },
                )
                .await?;
            count(&mut keyed, ended);
        }
        let changes = self.changes();
        Ok(service::KeyedSent::Sent {
            open,
            keyed,
            changed: changes.bytes,
            first_changed: changes.first,
            retries: changes.retries,
            raised: self.raised(),
        })
    }
}

/// The pair's pairwise key for `peer` in key entry zero.
pub(super) fn install_key(access: &mut OpenMac, peer: [u8; 6]) -> Result<(), Failure> {
    let mut hal = access.wifi_mac_hal();
    hal.configure_ccmp_association(MacCryptoInterface::Station, MacSppMode::Unauthenticated);
    match hal.install_station_ccmp_entry(
        0,
        MacCcmpKeyIdentity::Pairwise { peer },
        &crate::case_c::TEMPORAL_KEY,
        MacSppMode::Unauthenticated,
    ) {
        MacKeyInstallOutcome::Installed => Ok(()),
        _ => Err((tx_phase::KEY, 1)),
    }
}

/// Key entry zero cleared.
pub(super) fn remove_key(access: &mut OpenMac) {
    access.wifi_mac_hal().clear_ccmp_entry(0);
}

/// `ended`'s attempts counted into `ends`.
fn count(ends: &mut service::KindEnds, ended: Ended) {
    ends.frames = ends.frames.saturating_add(1);
    for end in core::iter::once(ended.first).chain(ended.again) {
        let cell = match end {
            service::FrameEnd::Acknowledged => &mut ends.acknowledged,
            service::FrameEnd::AckTimeout => &mut ends.ack_timeouts,
            _ => &mut ends.other,
        };
        *cell = cell.saturating_add(1);
    }
    if ended.again.is_some() {
        ends.again = ends.again.saturating_add(1);
    }
}

/// The octets of the shortest [`ProbeRequest`].
const PROBE_LENGTH: usize = service::PROBE_LENGTH;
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
                _ => oer_portable_values_bounded::bits::U8::<8>::field_usize::<0>(offset).get(),
            };
        }
        at = at.saturating_add(size);
        left = left.saturating_sub(size);
    }
    0
}

/// One broadcast Probe Request from `station`, `extra` octets past its
/// shortest ([`PROBE_LENGTH`]), `sequence` in its Sequence Control and its
/// filling ([`service::MARK_AT`]). It solicits no response.
///
/// IEEE 802.11-2020 9.3.3.9: Frame Control (type Management, subtype
/// Probe Request), Duration, Address 1 and Address 3 the broadcast
/// address, Address 2 the transmitter, Sequence Control; then the SSID
/// element (9.4.2.2, element ID 0) of [`service::PROBE_SSID`], never
/// the wildcard, and the Supported Rates element (9.4.2.3, element ID
/// 1) with 6 Mb/s.
pub(super) struct ProbeRequest {
    head: [u8; PROBE_LENGTH],
    extra: usize,
    sequence: u16,
}

impl ProbeRequest {
    pub(super) fn new(station: [u8; 6], extra: usize, sequence: u16) -> Self {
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
        Self {
            head: frame,
            extra,
            sequence,
        }
    }

    /// The frame's octet at `offset`.
    pub(super) fn octet(&self, offset: usize) -> u8 {
        self.head.get(offset).copied().unwrap_or_else(|| {
            filling(
                offset.saturating_sub(PROBE_LENGTH),
                self.extra,
                self.sequence,
            )
        })
    }
}

impl<'id> Sender<'_, 'id> {
    /// The power table the MAC's cold start wrote.
    pub(super) fn powers(&self) -> &'static TxPowerTable {
        self.powers
    }

    /// One [`ProbeRequest`] of `length` octets (its shortest, up to
    /// [`FRAME`]), awaited: its end.
    pub(super) async fn probe_request(
        &mut self,
        access: &mut OpenMac,
        station: [u8; 6],
        length: usize,
        sequence: u16,
        timer: &(impl Timer + SettleCounter),
    ) -> Result<service::FrameEnd, Failure> {
        #[expect(
            clippy::manual_clamp,
            reason = "`Ord::clamp` asserts its bounds at run time; this form has no panic path"
        )]
        let length = length.max(PROBE_LENGTH).min(FRAME);
        let frame = ProbeRequest::new(station, length.saturating_sub(PROBE_LENGTH), sequence);
        let ended = self
            .send(
                access,
                timer,
                Frame {
                    number: 0,
                    length,
                    cipher: Cipher::Open,
                    plan: Plan {
                        rate: Rate::Ofdm6M,
                        response: TxResponse::None,
                    },
                    keep: Keep::Never,
                    bytes: Compared::No,
                },
                |offset| frame.octet(offset),
            )
            .await?;
        Ok(ended.first)
    }
}

/// The ordinary queue as the MAC holds it now, in the service's words.
pub(super) fn queue_state(access: &mut OpenMac) -> service::QueueState {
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
        active_state: snapshot.mac_active_state.to_u8(),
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
pub(super) fn queue_power(access: &mut OpenMac) -> [service::Reading; 4] {
    let codes = access
        .wifi_mac_hal()
        .ordinary_tx_queue_snapshot(QUEUE)
        .power_codes;
    let reading = |index, code: MacTxPowerCode| service::Reading {
        item: service::Item::MacTxQueuePower,
        index,
        value: service::Value::Signed(i32::from(code.get().cast_signed())),
    };
    [
        reading(0, codes.data_primary),
        reading(1, codes.data_alternate),
        reading(2, codes.rts_primary),
        reading(3, codes.rts_alternate),
    ]
}
