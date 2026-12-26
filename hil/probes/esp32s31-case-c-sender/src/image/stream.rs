//! A stream (`stream`): the host's MSDUs through the data plane over the
//! same book and device as the probe's own frames, one chain at a time,
//! each chain's end settled before the next goes. The plane numbers, lays,
//! aggregates, bounds and retries as in the product; the probe gives it a
//! link, one TID's agreement and the rate the host asks, and counts.
use super::installed::Layout;
use super::rates::{Caps, ampdu_air, single_air};
use super::transmit::{
    Addresses, BUFFERS, BYTES, FRAME, KEY, ProbePort, Record, Sender, TxBuffer, edca, install_key,
    remove_key, tx_phase,
};
use super::{Duration, Failure, Timer, service, wait_micros};
use core::marker::PhantomData;
use core::num::NonZeroU8;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, BackoffDraw, BackoffSource, BlockAckReport, FrameRoom, FrontLength, HardwareIs,
    InterfaceRole, Laying, LayingBlock, NoBuffer, NotLaid, OnChannel, OpenGate, PhyRate, PortBase,
    PortRate, PortRates, Publish, Published, QueueNow, RetryPlan, RetryStage, Sent, SentOf,
    Settlement, SingleEnd, Station, SupportedEdca, TxContender, TxOutcome, TxPort, TxTypes,
    Waiting,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::events::{AggregateSettled, DataEvent};
use oer_protocols_ieee80211_core_datapath::names::QueueOf;
use oer_protocols_ieee80211_core_datapath::numbers::{KeyNumbers, KeySerial};
use oer_protocols_ieee80211_core_datapath::plane::{
    AggregateRates, BssData, DataPlan, DataPlane, Form, HtLimits, NewLink, Order, PeerLink,
    PlanRates, PlaneRoom, PpduPlan, Publishing, Starting, TxWindow,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::NextWindow;
use oer_protocols_ieee80211_core_upper_mac::management::unicast;
use oer_protocols_ieee80211_core_upper_mac::protection::{
    BssProtection, RtsThreshold, TxopRtsThreshold, Widest,
};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::data::{DataHeaderTemplate, PeerQos};
use oer_protocols_ieee80211_wire::he::{BssColor, TxopRtsSaid};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::ResponseSnr;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::{NoDenial, TxSent};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::OpenMac;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{Block, Room};
use service::{AmpduAir, Disturb, SingleAir, StreamCipher, StreamEnded, StreamPpdu, Streamed};

/// The time a stream's MSDU has to leave, in TU: longer than its longest
/// aggregate (a PPDU's 5.5 ms) sent as often as the plane retries.
const LIFETIME_TU: u16 = 200;
/// How long a chain's settlement is awaited: its lifetime and as much again
/// for its end to be read.
const BOUND_MS: u32 = 2 * LIFETIME_TU as u32 + 1;
/// The standard's contention with that lifetime.
const EDCA: SupportedEdca<Caps> = edca::<LIFETIME_TU>();
/// How often a frame no answer names goes again: as a member of an
/// aggregate, and as a single.
const ATTEMPTS: NonZeroU8 = match NonZeroU8::new(4) {
    Some(attempts) => attempts,
    None => panic!("a frame goes at least once"),
};
/// The EtherType of a stream's MSDUs: IEEE 802's Local Experimental
/// Ethertype 1 (IEEE Std 802-2014, 9.2.4).
const ETHER_TYPE: [u8; 2] = [0x88, 0xb5];
/// An Ethernet frame of a stream: its header, then the most octets an MSDU
/// of it carries.
pub(super) type Msdu = [u8; ETHERNET + FRAME];
/// An Ethernet header's octets.
const ETHERNET: usize = 14;
static MSDU: static_cell::ConstStaticCell<Msdu> =
    static_cell::ConstStaticCell::new([0; ETHERNET + FRAME]);

/// The place of a stream's MSDU, taken once.
pub(super) fn msdu() -> Result<&'static mut Msdu, Failure> {
    MSDU.try_take().ok_or((tx_phase::PLACE, 4))
}

/// The most frames of a disturbed stream's first chain: the other buffers
/// are for what waits behind it, of which one is withdrawn.
const FIRST_CHAIN: u16 = 3;

/// What the plane's transmit side saw of the chains' ends.
struct Seen<'s> {
    tally: &'s mut service::StreamTally,
    /// Whether the next answer that acknowledges a frame loses one.
    disturb: Disturb,
    /// The BlockAck the last chain's end carried, as the MAC captured it.
    block_ack: Option<BlockAckReport>,
    settlement: &'s mut service::CycleSpans,
    #[cfg(feature = "measure-facts")]
    saved: &'s mut Saved,
}

/// MEASURE: what lay in the buffers and the descriptors under the pattern.
#[cfg(feature = "measure-facts")]
pub(super) struct Saved {
    octets: [[u8; 1620]; BUFFERS],
    words: [[u32; 3]; BUFFERS],
}

/// MEASURE: the two TIDs of [`Disturb::TwoQueues`].
const VOICE: WmmUserPriority = match WmmUserPriority::new(6) {
    Some(tid) => tid,
    None => panic!("a user priority"),
};
#[cfg(feature = "measure-facts")]
const BEST_EFFORT: WmmUserPriority = match WmmUserPriority::new(0) {
    Some(tid) => tid,
    None => panic!("a user priority"),
};

/// MEASURE: the lists of best effort and of voice, and each one's hardware queue.
#[cfg(feature = "measure-facts")]
fn lists() -> [(TxList<1>, usize); 2] {
    use oer_protocols_ieee80211_core_datapath::queues::QueueId;
    [
        (QueueId::of_tid(BEST_EFFORT).list(), 0),
        (QueueId::of_tid(VOICE).list(), 2),
    ]
}

/// MEASURE: the pattern over every buffer and every descriptor, the queue watched for 2 ms, what
/// changed counted, and all put back. No chain is out.
#[cfg(feature = "measure-facts")]
fn pattern<K: SettleCounter + Clock>(
    port: &mut ProbePort<'_, '_, '_, K>,
    seen: &mut Seen<'_>,
    ended: TxList<1>,
) {
    use oer_ip_espressif_wifi_mac_block::MacTxQueueIndex;
    use oer_portable_values_bounded::Index;
    use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::TxMac;
    const OCTET: u8 = 0xa5;
    const WORDS: [u32; 3] = [0xa5a5_a5a5; 3];
    const QUEUES: [MacTxQueueIndex; 4] = [
        MacTxQueueIndex::Zero,
        MacTxQueueIndex::One,
        MacTxQueueIndex::Two,
        MacTxQueueIndex::Three,
    ];
    // The other queue, where its chain is out: what it has is left alone, and it is not watched.
    let other = lists()
        .into_iter()
        .find(|(list, _)| *list != ended && port.queue(*list).out.get() != 0);
    let left =
        |book: &super::transmit::TxBook, at| other.is_some_and(|(list, _)| book.holds(list, at));
    let Saved { octets, words } = &mut *seen.saved;
    let device = &mut *port.device;
    for (at, (octets, words)) in Index::<BUFFERS>::every().zip(octets.iter_mut().zip(&mut *words)) {
        if left(port.book, at) {
            continue;
        }
        if let Some(room) = port.book.memory_mut(at) {
            for (cell, saved) in room.whole_mut().iter_mut().zip(octets) {
                *saved = core::mem::replace(cell, OCTET);
            }
        }
        *words = device.parts.installation.exchange(at, WORDS);
    }
    let mut risen = 0_u32;
    let mut beside = false;
    let mut meanwhile = false;
    if let TxMac::Runs(mac, _) = &mut device.mac {
        let began = device.parts.counter.now();
        beside = other
            .and_then(|(_, hardware)| QUEUES.get(hardware))
            .is_some_and(|queue| mac.stands_tx(*queue).1);
        let watched = || {
            QUEUES
                .iter()
                .enumerate()
                .filter(|(at, _)| other.is_none_or(|(_, hardware)| hardware != *at))
                .map(|(_, queue)| queue)
        };
        while device.parts.counter.now().saturating_duration_since(began) < Duration::from_millis(2)
        {
            let mut ends = mac.tx_ends();
            let rose = watched().any(|queue| ends.take(*queue).is_some());
            let stands = watched().any(|queue| {
                let (enable, valid) = mac.stands_tx(*queue);
                enable || valid
            });
            risen = risen.saturating_add(u32::from(rose || stands));
            meanwhile |= other
                .and_then(|(_, hardware)| QUEUES.get(hardware))
                .is_some_and(|queue| ends.take(*queue).is_some() || mac.stands_tx(*queue).1);
        }
    }
    let (mut changed, mut patterned) = (0_u32, 0_u32);
    for (at, (octets, words)) in Index::<BUFFERS>::every().zip(octets.iter().zip(&*words)) {
        if left(port.book, at) {
            continue;
        }
        if let Some(room) = port.book.memory_mut(at) {
            for (cell, saved) in room.whole_mut().iter_mut().zip(octets) {
                patterned = patterned.saturating_add(1);
                changed = changed.saturating_add(u32::from(*cell != OCTET));
                *cell = *saved;
            }
        }
        for (found, laid) in device
            .parts
            .installation
            .exchange(at, *words)
            .into_iter()
            .zip(WORDS)
        {
            patterned = patterned.saturating_add(4);
            changed = changed.saturating_add(u32::from(found != laid));
        }
    }
    let counts = device.parts.air.counts();
    let tally = &mut *seen.tally;
    tally.watched = tally.watched.saturating_add(1);
    tally.beside = tally.beside.saturating_add(u16::from(beside));
    tally.meanwhile = tally.meanwhile.saturating_add(u16::from(meanwhile));
    tally.with_other = tally.with_other.saturating_add(u16::from(other.is_some()));
    tally.patterned = tally.patterned.saturating_add(patterned);
    tally.changed = tally.changed.saturating_add(changed);
    tally.risen = tally.risen.saturating_add(risen);
    // The device's counts are of its whole opening: the host takes the stream before away.
    tally.ends = counts.ends;
    tally.enable_stood = counts.enable_stood;
    tally.valid_stood = counts.valid_stood;
}

/// What the plane is told of an end `sent`, and the end counted: the one
/// answer to disturb loses its oldest acknowledged frame.
fn seen(seen: &mut Seen<'_>, sent: TxSent) -> TxSent {
    let Seen {
        tally,
        disturb,
        block_ack,
        ..
    } = seen;
    let add = |count: &mut u16| *count = count.saturating_add(1);
    *block_ack = None;
    match sent {
        Sent::Single { went, outcome } => {
            add(&mut tally.singles);
            let outcome = match outcome {
                TxOutcome::Ended(SingleEnd::Delivered(_))
                    if *disturb == Disturb::WithdrawAndKeep =>
                {
                    *disturb = Disturb::Nothing;
                    TxOutcome::Ended(SingleEnd::AckTimeout)
                }
                TxOutcome::Ended(SingleEnd::Delivered(_)) => {
                    add(&mut tally.acknowledged);
                    outcome
                }
                TxOutcome::Ended(SingleEnd::AckTimeout) => {
                    add(&mut tally.unanswered);
                    outcome
                }
                _ => {
                    add(&mut tally.other);
                    outcome
                }
            };
            Sent::Single { went, outcome }
        }
        Sent::Aggregate { went, outcome } => {
            add(&mut tally.aggregates);
            let outcome = match outcome {
                TxOutcome::Ended(AggregateEnd::Delivered { report, ack }) => {
                    *block_ack = Some(report);
                    let told = if *disturb == Disturb::WithdrawAndKeep && report.bitmap != 0 {
                        *disturb = Disturb::Nothing;
                        // The lowest bit set is the oldest frame named.
                        report.bitmap & report.bitmap.wrapping_sub(1)
                    } else {
                        report.bitmap
                    };
                    TxOutcome::Ended(AggregateEnd::Delivered {
                        report: BlockAckReport::new(report.start_sequence, told),
                        ack,
                    })
                }
                TxOutcome::Ended(AggregateEnd::AckTimeout) => {
                    add(&mut tally.unanswered);
                    outcome
                }
                _ => {
                    add(&mut tally.other);
                    outcome
                }
            };
            Sent::Aggregate { went, outcome }
        }
    }
}

/// The plane's transmit side: the book and the device, lent for a call, and
/// what their ends came to.
struct Transmit<'t, 's, 'p, 'a, 'm, 'id, K: SettleCounter + Clock> {
    port: &'t mut ProbePort<'p, 'a, 'm, K>,
    seen: &'t mut Seen<'s>,
    brand: PhantomData<fn(&'id ()) -> &'id ()>,
}

impl<'id, K: SettleCounter + Clock> PortBase<'id> for Transmit<'_, '_, '_, '_, '_, 'id, K> {
    type Caps = Caps;
    type Layout = Layout;
}

impl<K: SettleCounter + Clock> TxTypes for Transmit<'_, '_, '_, '_, '_, '_, K> {
    type Room = Room<TxBuffer, BUFFERS>;
    type Block = Block<TxBuffer, BUFFERS>;
    type Ack = ResponseSnr;
    type BlockAck = ResponseSnr;
    type Denial = NoDenial;
}

impl<'id, K: SettleCounter + Clock> TxPort<TxList<1>, Record, Caps, BYTES, BUFFERS>
    for Transmit<'_, '_, '_, '_, '_, 'id, K>
{
    fn lend(&mut self, queue: TxList<1>, front: FrontLength) -> Result<Self::Room, NoBuffer> {
        self.port.lend(queue, front)
    }

    fn lay<I: InterfaceRole, T>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(TxList<1>, &mut [u8]) -> Result<Laying<Record, BYTES>, T>,
    ) -> Result<(), NotLaid<T>> {
        self.port.lay::<I, T>(room, write)
    }

    fn unused(&mut self, room: Self::Room) {
        self.port.unused(room);
    }

    fn lend_block(&mut self) -> Result<Self::Block, NoBuffer> {
        self.port.lend_block()
    }

    fn lay_block<I: InterfaceRole, T>(
        &mut self,
        queue: TxList<1>,
        block: Self::Block,
        length: Length<BYTES>,
        write: impl FnOnce(&mut [u8]) -> Result<LayingBlock<Record>, T>,
    ) -> Result<(), T> {
        self.port.lay_block::<I, T>(queue, block, length, write)
    }

    fn block_unused(&mut self, block: Self::Block) {
        self.port.block_unused(block);
    }

    fn buffers_free(&self) -> Length<BUFFERS> {
        self.port.buffers_free()
    }

    fn rooms_out(&self) -> Length<BUFFERS> {
        self.port.rooms_out()
    }

    fn disown(&mut self, queue: TxList<1>) {
        self.port.disown(queue);
    }

    fn publish<'c>(
        &mut self,
        queue: TxList<1>,
        publication: &mut impl Publish<'c, Record, Caps>,
    ) -> Published<Record> {
        self.port.publish(queue, publication)
    }

    fn settle<T: Settlement<Record>>(
        &mut self,
        ended: impl FnOnce(TxList<1>, SentOf<Self>) -> T,
    ) -> Option<T> {
        let Self { port, seen: at, .. } = self;
        let counter = port.device.parts.counter;
        let began = counter.sample();
        #[cfg(feature = "measure-facts")]
        let mut of = None;
        let settled = port.settle(|queue, sent| {
            #[cfg(feature = "measure-facts")]
            {
                of = Some(queue);
            }
            ended(queue, seen(at, sent))
        });
        let span = counter.sample().since(began);
        if settled.is_some() {
            #[cfg(not(feature = "measure-span"))]
            at.settlement.add(span);
            #[cfg(feature = "measure-span")]
            {
                // The detach alone in place of the settlement; `ends` sums the empty spans.
                let _ = span;
                let counts = port.device.parts.air.counts();
                let (spans, cycles) = (&mut *at.settlement, counts.span_detach);
                spans.least = if spans.count == 0 {
                    cycles
                } else {
                    spans.least.min(cycles)
                };
                spans.most = spans.most.max(cycles);
                spans.count = spans.count.saturating_add(1);
                spans.sum = spans.sum.saturating_add(cycles);
                at.tally.ends = at.tally.ends.saturating_add(counts.span_empty);
            }
            #[cfg(feature = "measure-facts")]
            if let Some(of) = of {
                pattern(port, at, of);
            }
        }
        settled
    }

    fn queue(&self, queue: TxList<1>) -> QueueNow<BUFFERS> {
        self.port.queue(queue)
    }

    fn air(&self, contender: TxContender) -> HardwareIs {
        self.port.air(contender)
    }

    fn withdraw(&mut self, queue: TxList<1>) -> Option<Record> {
        self.port.withdraw(queue)
    }

    fn rewrite(&mut self, queue: TxList<1>, write: impl FnMut(&mut Record, Waiting<'_>)) {
        self.port.rewrite(queue, write)
    }
}

/// What a stream's MSDUs are laid with: the plane that takes them and the
/// link's numbers.
struct Source<'f> {
    plane: DataPlane<'f, Caps, (), Station, 1>,
    /// Every MSDU of the stream, one and the same.
    frame: &'f [u8],
    queue: QueueOf<Station, 1>,
    key: Option<KeyNumbers>,
    cycles: &'f mut service::CycleSpans,
}

/// What became of a stream's next MSDU.
enum Took {
    Laid,
    /// The plane lets no buffer be lent now, or the book has none.
    Waits,
    /// Its buffer was lent, and the frame was not laid.
    Refused,
}

impl Source<'_> {
    /// The next MSDU: a buffer is lent, the frame is copied there and laid.
    fn lay<K: SettleCounter + Clock>(
        &mut self,
        tx: &mut Transmit<'_, '_, '_, '_, '_, '_, K>,
        now: oer_portable_time_values::Instant,
    ) -> Took {
        let Ok(front) = self.plane.may_lend(tx, &QueueSet::ALL, self.queue) else {
            return Took::Waits;
        };
        let Ok(mut room) = tx.lend(self.queue.id().list(), front) else {
            return Took::Waits;
        };
        let payload = self
            .frame
            .len()
            .checked_sub(ETHERNET)
            .map(Length::<FRAME>::new);
        let place = front
            .get()
            .checked_sub(ETHERNET)
            .and_then(|at| room.octets().get_mut(at..));
        let (Some(Ok(payload)), Some(place)) = (payload, place) else {
            tx.unused(room);
            return Took::Refused;
        };
        oer_portable_values_bounded::copy(place, self.frame);
        let key = self.key.as_mut();
        let laid = self
            .plane
            .lay(tx, self.queue.peer(), room, payload, now, (KEY, || key));
        match laid {
            Ok(()) => Took::Laid,
            Err(_) => Took::Refused,
        }
    }
}

/// What a stream leaves in its caller's place, since its future is long enough without it.
pub(super) struct Kept {
    /// What it came to.
    pub(super) came: Streamed,
    /// Its one peer in the plane, new for each stream.
    peers: PlaneRoom<(), 1>,
    #[cfg(feature = "measure-facts")]
    saved: Saved,
}

impl Kept {
    pub(super) const NEW: Self = Self {
        came: Streamed::of(StreamEnded::Sent),
        peers: PlaneRoom::EMPTY,
        #[cfg(feature = "measure-facts")]
        saved: Saved {
            octets: [[0; 1620]; BUFFERS],
            words: [[0; 3]; BUFFERS],
        },
    };
}

/// The stream's rates: one of each kind.
#[derive(Clone, Copy)]
struct Rates {
    single: PhyRate,
    aggregate: Option<PhyRate>,
}

impl Rates {
    /// Whether the channel of `on` carries them.
    fn carried(self, on: &OnChannel<'_, Caps>) -> bool {
        on.rate(self.single).is_some()
            && self.aggregate.is_none_or(|rate| {
                let rate = on.rate(rate).and_then(|rate| on.ampdu_rate(rate));
                rate.is_some()
            })
    }

    /// Those of one publication; `None` when the channel does not carry the single's.
    fn minted<'a, 'c>(self, on: &'a OnChannel<'c, Caps>) -> Option<Minted<'a, 'c>> {
        let single = on.rate(self.single)?;
        Some(Minted {
            single,
            of: self,
            on,
        })
    }
}

/// The rates of one publication.
struct Minted<'a, 'c> {
    single: PortRate<'c, Caps>,
    of: Rates,
    on: &'a OnChannel<'c, Caps>,
}

impl<'c> PlanRates<'c, Caps, (), 1> for Minted<'_, 'c> {
    fn single(&mut self, _kept: &(), _plan: PpduPlan<1>, _widest: Widest) -> DataPlan<'c, Caps> {
        DataPlan::Peer(RetryPlan::new(RetryStage {
            rate: self.single,
            transmissions: ATTEMPTS,
        }))
    }

    fn aggregate(
        &mut self,
        _kept: &(),
        _plan: PpduPlan<1>,
        _widest: Widest,
    ) -> Option<AggregateRates<'c, Caps>> {
        let rate = self.on.rate(self.of.aggregate?)?;
        let rate = self.on.ampdu_rate(rate)?;
        Some(AggregateRates { rate })
    }
}

/// No backoff: the stream is alone in its queue, as every frame of the
/// probe.
struct NoBackoff;

impl BackoffSource for NoBackoff {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// What the plane told of one step.
#[derive(Default)]
struct Told {
    aggregate: Option<AggregateSettled>,
    lost: u16,
    before_start: u8,
}

impl EventSink<DataEvent> for Told {
    fn event(&mut self, event: DataEvent) {
        match event {
            DataEvent::DataLost(_) => self.lost = self.lost.saturating_add(1),
            DataEvent::AggregateSettled(settled) => self.aggregate = Some(settled),
            DataEvent::BlockAckStartsAhead { frames, .. } => self.before_start = frames,
            DataEvent::AloneSettled { .. }
            | DataEvent::MsduRefused(_)
            | DataEvent::BlockAckOverstated { .. } => {}
        }
    }
}

/// The stream's link from `to`'s transmitter to its BSSID; its TID and
/// that TID's window.
struct Linked {
    bss: BssData<Caps>,
    peer: PeerLink,
    tid: WmmUserPriority,
    start: SequenceNumber,
    window: Option<TxWindow>,
}

/// The link of `request`, or the refusal of a request outside what the
/// sender sends: a receiver whose address is a group's is no receiver.
fn linked(to: &Addresses, request: &service::Stream) -> Result<Linked, service::Refusal> {
    if !service::STREAM_LENGTHS.contains(&request.length) {
        return Err(service::Refusal::LengthOutOfRange);
    }
    let color = BssColor::new(request.bss.color).ok_or(service::Refusal::NoSuchColor)?;
    let start = SequenceNumber::new(request.start).ok_or(service::Refusal::NoSuchWindow)?;
    let (window, spacing) = match request.ppdu {
        StreamPpdu::Singles { .. } => (None, MinimumMpduStartSpacing::NoRestriction),
        StreamPpdu::Aggregates {
            window, spacing, ..
        } => {
            if !(1..=64).contains(&window) {
                return Err(service::Refusal::NoSuchWindow);
            }
            (
                Some(TxWindow::new(
                    start,
                    BlockAckWindow::new(u16::from(window)).ok_or(service::Refusal::NoSuchWindow)?,
                )),
                match spacing {
                    service::Spacing::NoRestriction => MinimumMpduStartSpacing::NoRestriction,
                    service::Spacing::Us16 => MinimumMpduStartSpacing::Us16,
                },
            )
        }
    };
    let individual = |address: [u8; 6]| IndividualAddress::new(Eui48::new(address));
    let header = individual(to.transmitter)
        .zip(individual(to.bssid).and_then(Bssid::new))
        .map(|(own, bssid)| {
            DataHeaderTemplate::to_access_point(
                OwnAddress::new(own),
                bssid,
                PeerQos::Qos,
                match request.cipher {
                    StreamCipher::Open => LinkProtection::Open,
                    StreamCipher::Ccmp128 => LinkProtection::Ccmp,
                },
            )
        });
    header
        .zip(WmmUserPriority::new(request.category.tid()))
        .map(|(header, tid)| Linked {
            bss: BssData {
                edca: EDCA,
                protection: BssProtection {
                    he_txop_rts_threshold: match request.bss.threshold {
                        service::RtsThreshold::Off => TxopRtsThreshold::Off,
                        // One unit, 32 us: every HE PPDU and its response last longer.
                        service::RtsThreshold::Every => {
                            TxopRtsThreshold::Off.after(TxopRtsSaid::from_field(1))
                        }
                    },
                    ..BssProtection::UNPROTECTED
                },
                widest: Widest::Channel,
                color,
                // The probe writes nothing of the engine's own.
                own: unicast(LegacyRate::Ofdm6M),
            },
            peer: PeerLink {
                header,
                retry: window.map(|_| AggregateRetry {
                    attempts: ATTEMPTS.get(),
                }),
                ht: window.map(|_| HtLimits {
                    spacing,
                    max_length: oer_protocols_ieee80211_wire::ampdu::PsduOctets::new(65_535),
                }),
                windows: [None; 8],
                management: oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected,
                sleeps: Duration::ZERO,
            },
            tid,
            start,
            window,
        })
        .ok_or(service::Refusal::NoReceiver)
}

impl<'id> Sender<'_, 'id> {
    /// The host's `request` from `to`'s transmitter to its receiver; what
    /// it came to is written into `kept`, the caller's place for it.
    pub(super) async fn stream(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        (to, request, msdu): (&Addresses, &service::Stream, &mut Msdu),
        gate: &OpenGate<'_, 'id>,
        kept: &mut Kept,
    ) {
        kept.came = Streamed::of(StreamEnded::Sent);
        let (link, rates) = match self.planned(to, request) {
            Ok(planned) => planned,
            Err(refusal) => {
                kept.came.ended = StreamEnded::Refused(refusal);
                return;
            }
        };
        let sent = match request.cipher {
            StreamCipher::Open => {
                self.chains(
                    access,
                    timer,
                    (to, request, msdu),
                    (&link, &rates, gate),
                    kept,
                )
                .await
            }
            StreamCipher::Ccmp128 => {
                install_key(access, to.receiver);
                let sent = self
                    .chains(
                        access,
                        timer,
                        (to, request, msdu),
                        (&link, &rates, gate),
                        kept,
                    )
                    .await;
                remove_key(access);
                sent
            }
        };
        kept.came.tally.raised = self.raised();
        if let Err((phase, index)) = sent {
            kept.came.ended = StreamEnded::Failed(service::Failure { phase, index });
        }
    }

    /// `request`'s link and rates.
    fn planned(
        &mut self,
        to: &Addresses,
        request: &service::Stream,
    ) -> Result<(Linked, Rates), service::Refusal> {
        let link = linked(to, request)?;
        // A frame of an aggregating stream with none to join it goes alone.
        let (single, aggregate) = match request.ppdu {
            StreamPpdu::Singles { rate } => (rate, None),
            StreamPpdu::Aggregates { rate, .. } => (
                match rate {
                    AmpduAir::Ht(_) => SingleAir::Legacy(service::Rate::Ofdm24M),
                    AmpduAir::He(rate) => SingleAir::He(rate),
                },
                Some(rate),
            ),
        };
        let single = single_air(single).ok_or(service::Refusal::NoSuchRate)?;
        let aggregate = match aggregate {
            None => None,
            Some(rate) => Some(ampdu_air(rate).ok_or(service::Refusal::NoSuchRate)?),
        };
        let rates = Rates { single, aggregate };
        if !self.radio.on_channel(|_, on| rates.carried(on)) {
            return Err(service::Refusal::NoSuchRate);
        }
        Ok((link, rates))
    }

    /// `f` with the plane's transmit side.
    fn with_transmit<K: SettleCounter + Clock, T>(
        &mut self,
        access: &mut OpenMac,
        counter: &K,
        seen: &mut Seen<'_>,
        f: impl for<'c> FnOnce(&mut Transmit<'_, '_, '_, '_, '_, 'id, K>, &OnChannel<'c, Caps>) -> T,
    ) -> T {
        self.with_port(access.transmit(), counter, |port, on| {
            let mut transmit = Transmit {
                port,
                seen,
                brand: PhantomData,
            };
            f(&mut transmit, on)
        })
    }

    /// The stream's chains, its key installed: what the host asked laid as
    /// the plane takes it, each chain published and its end settled.
    async fn chains(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        (to, request, msdu): (&Addresses, &service::Stream, &mut Msdu),
        (link, rates, gate): (&Linked, &Rates, &OpenGate<'_, 'id>),
        kept: &mut Kept,
    ) -> Result<(), Failure> {
        let Linked {
            bss,
            peer,
            tid,
            start,
            window,
        } = *link;
        let queue = QueueOf::<Station, 1>::of_tid(tid);
        // The MSDU, every one the same octets: to the receiver, from the
        // transmitter, each octet after the header its offset's low byte.
        let header = [to.receiver, to.transmitter]
            .into_iter()
            .flatten()
            .chain(ETHER_TYPE);
        let body = (0..=u16::MAX).map(|offset| {
            let [low, _] = offset.to_le_bytes();
            low
        });
        for (cell, octet) in msdu.iter_mut().zip(header.chain(body)) {
            *cell = octet;
        }
        let frame = msdu
            .get(..ETHERNET.saturating_add(usize::from(request.length)))
            .ok_or((tx_phase::STREAM, 1))?;
        let key = match request.cipher {
            StreamCipher::Open => None,
            StreamCipher::Ccmp128 => Some(KeyNumbers::of_new_key(KeySerial::BEFORE_ANY)),
        };
        // Everything of the stream goes, under the one key.
        let order = Order {
            form: Form::Fits,
            key: key.as_ref().map(KeyNumbers::serial),
        };
        let Streamed {
            tally,
            intake,
            publication,
            settlement,
            block_acks,
            ..
        } = &mut kept.came;
        let mut seen = Seen {
            tally,
            disturb: request.disturb,
            block_ack: None,
            settlement,
            #[cfg(feature = "measure-facts")]
            saved: &mut kept.saved,
        };
        kept.peers = PlaneRoom::EMPTY;
        let mut laying = Source {
            plane: DataPlane::new(&mut kept.peers, bss, RtsThreshold::Off),
            frame,
            queue,
            key,
            cycles: intake,
        };
        let made = NewLink {
            data: peer,
            first: start,
        };
        laying.plane.link(queue.peer(), made, ());
        if let Some(window) = window {
            laying.plane.agreement(queue, window);
        }
        if request.disturb == Disturb::TwoQueues {
            return self
                .two(
                    access,
                    timer,
                    &mut seen,
                    (&mut laying, publication),
                    (request, order, rates, gate),
                )
                .await;
        }
        // Whether the disturbed stream's withdrawal is still to come.
        let mut disturb = request.disturb;
        loop {
            let most = match disturb {
                Disturb::WithdrawAndKeep => request.frames.min(FIRST_CHAIN),
                Disturb::Nothing | Disturb::NoAnswer | Disturb::TwoQueues => request.frames,
            };
            self.lay(access, timer, &mut seen, &mut laying, most)?;
            if request.disturb == Disturb::NoAnswer {
                // The Ack Policy of what waits: No Ack (IEEE Std 802.11-2020, 9.2.4.5.4).
                self.with_transmit(access, timer, &mut seen, |tx, _| {
                    tx.rewrite(queue.id().list(), |_, waiting| {
                        if let Waiting::Mpdu(mpdu) = waiting
                            && let Some(control) = mpdu.get_mut(24)
                        {
                            *control |= 0x20;
                        }
                    });
                });
            }
            let waiting = self.with_transmit(access, timer, &mut seen, |tx, _| {
                tx.queue(queue.id().list()).waiting().get()
            });
            if waiting == 0 {
                if seen.tally.laid >= request.frames {
                    return Ok(());
                }
                return Err((tx_phase::STREAM, 5));
            }
            let head = laying.plane.window(queue).map(|window| window.head);
            let newest = start.wrapping_add(seen.tally.laid.saturating_sub(1));
            let mut told = Told::default();
            let now = timer.now();
            let (went, cycles) = self.with_transmit(access, timer, &mut seen, |tx, on| {
                let began = timer.sample();
                // The channel is the one on which the stream was planned.
                let Some(mut rates) = rates.minted(on) else {
                    return (Publishing::Nothing, timer.sample().since(began));
                };
                let went = laying.plane.publish(
                    tx,
                    gate,
                    |_| Some(order),
                    QueueSet::first,
                    Starting {
                        now,
                        rates: &mut rates,
                        draws: &mut NoBackoff,
                    },
                    &mut told,
                );
                (went, timer.sample().since(began))
            });
            seen.tally.lost = seen.tally.lost.saturating_add(told.lost);
            match went {
                Publishing::Went => publication.add(cycles),
                // Every frame that waited had outlived its lifetime.
                Publishing::Dropped => continue,
                Publishing::Nothing => return Err((tx_phase::STREAM, 4)),
            }
            if disturb == Disturb::WithdrawAndKeep {
                // Its chain is on the air, or just ended. What waits behind
                // an aggregate fills the buffers, so the next frame is laid
                // into the one the withdrawal gave.
                self.lay(access, timer, &mut seen, &mut laying, request.frames)?;
                self.with_transmit(access, timer, &mut seen, |tx, _| {
                    tx.withdraw(queue.id().list())
                })
                .ok_or((tx_phase::STREAM, 3))?;
                seen.tally.withdrawn = seen.tally.withdrawn.saturating_add(1);
                self.lay(access, timer, &mut seen, &mut laying, request.frames)?;
                disturb = Disturb::Nothing;
            }
            let end = now
                .checked_add(Duration::from_millis(BOUND_MS))
                .ok_or((tx_phase::END, 0))?;
            let mut told = Told::default();
            let window = loop {
                let now = timer.now();
                let ended = self.with_transmit(access, timer, &mut seen, |tx, _| {
                    laying
                        .plane
                        .completed(tx, now, |_| u16::from(ATTEMPTS.get()), &mut told)
                        .map(|ended| ended.window)
                });
                if let Some(window) = ended {
                    break window;
                }
                if now >= end {
                    return Err(self.unsettled());
                }
                wait_micros(timer, 50).await;
            };
            let tally = &mut *seen.tally;
            tally.lost = tally.lost.saturating_add(told.lost);
            tally.before_start = tally
                .before_start
                .saturating_add(u16::from(told.before_start));
            tally.transmitted = tally
                .transmitted
                .saturating_add(told.aggregate.as_ref().map_or(1, |it| it.members.into()));
            let Some(settled) = told.aggregate else {
                // A single: the window widens for one kept, and for no other.
                tally.kept = tally
                    .kept
                    .saturating_add(u16::from(window == NextWindow::Widened));
                continue;
            };
            tally.largest = tally.largest.max(settled.members);
            tally.acknowledged = tally
                .acknowledged
                .saturating_add(u16::from(settled.acknowledged));
            tally.kept = tally.kept.saturating_add(u16::from(settled.retried));
            if let Some((report, head)) = seen.block_ack.zip(head) {
                // The stream's first ones are named; the rest are counted.
                let _full = block_acks.push(service::BlockAckSeen {
                    head: head.get(),
                    newest: newest.get(),
                    members: settled.members,
                    start: report.start_sequence.get(),
                    bitmap: report.bitmap,
                });
            }
        }
    }

    /// MEASURE: half the frames in best effort and half in voice: a chain of each is published
    /// before either end is taken.
    async fn two(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        seen: &mut Seen<'_>,
        (laying, publication): (&mut Source<'_>, &mut service::CycleSpans),
        (request, order, rates, gate): (&service::Stream, Order, &Rates, &OpenGate<'_, 'id>),
    ) -> Result<(), Failure> {
        const HALF: u16 = BUFFERS as u16 / 2;
        let queues = [laying.queue, QueueOf::<Station, 1>::of_tid(VOICE)];
        let [_, voice] = queues;
        if let Some(window) = laying.plane.window(laying.queue) {
            laying.plane.agreement(voice, window);
        }
        loop {
            let mut waiting = 0_usize;
            for queue in queues {
                laying.queue = queue;
                let waits = |of: &mut Self, access: &mut OpenMac, seen: &mut Seen<'_>| {
                    of.with_transmit(access, timer, seen, |tx, _| {
                        tx.queue(queue.id().list()).waiting().get()
                    })
                };
                // As many as half the buffers, those that were kept among them.
                let kept = u16::try_from(waits(self, access, seen)).unwrap_or(HALF);
                let most = seen
                    .tally
                    .laid
                    .saturating_add(HALF.saturating_sub(kept))
                    .min(request.frames);
                self.lay(access, timer, seen, laying, most)?;
                waiting = waiting.saturating_add(waits(self, access, seen));
            }
            if waiting == 0 {
                return if seen.tally.laid >= request.frames {
                    Ok(())
                } else {
                    Err((tx_phase::STREAM, 5))
                };
            }
            let now = timer.now();
            let mut told = Told::default();
            // One call gives each category that has a free hardware queue its chain.
            let (went, cycles) = self.with_transmit(access, timer, seen, |tx, on| {
                let began = timer.sample();
                let Some(mut rates) = rates.minted(on) else {
                    return (Publishing::Nothing, timer.sample().since(began));
                };
                let went = laying.plane.publish(
                    tx,
                    gate,
                    |_| Some(order),
                    QueueSet::first,
                    Starting {
                        now,
                        rates: &mut rates,
                        draws: &mut NoBackoff,
                    },
                    &mut told,
                );
                (went, timer.sample().since(began))
            });
            seen.tally.lost = seen.tally.lost.saturating_add(told.lost);
            match went {
                Publishing::Went => publication.add(cycles),
                Publishing::Dropped => continue,
                Publishing::Nothing => return Err((tx_phase::STREAM, 4)),
            }
            let mut out = self.with_transmit(access, timer, seen, |tx, _| {
                queues
                    .iter()
                    .filter(|queue| tx.queue(queue.id().list()).out.get() != 0)
                    .count()
            });
            seen.tally.both = seen.tally.both.saturating_add(u16::from(out == 2));
            let end = now
                .checked_add(Duration::from_millis(BOUND_MS))
                .ok_or((tx_phase::END, 0))?;
            while out != 0 {
                let now = timer.now();
                let mut told = Told::default();
                let ended = self.with_transmit(access, timer, seen, |tx, _| {
                    laying
                        .plane
                        .completed(tx, now, |_| u16::from(ATTEMPTS.get()), &mut told)
                        .map(|ended| ended.window)
                });
                let Some(window) = ended else {
                    if now >= end {
                        return Err(self.unsettled());
                    }
                    wait_micros(timer, 50).await;
                    continue;
                };
                out = out.saturating_sub(1);
                let tally = &mut *seen.tally;
                tally.lost = tally.lost.saturating_add(told.lost);
                tally.transmitted = tally
                    .transmitted
                    .saturating_add(told.aggregate.as_ref().map_or(1, |it| it.members.into()));
                match told.aggregate {
                    None => {
                        tally.kept = tally
                            .kept
                            .saturating_add(u16::from(window == NextWindow::Widened));
                    }
                    Some(settled) => {
                        tally.largest = tally.largest.max(settled.members);
                        tally.acknowledged = tally
                            .acknowledged
                            .saturating_add(u16::from(settled.acknowledged));
                        tally.kept = tally.kept.saturating_add(u16::from(settled.retried));
                    }
                }
            }
        }
    }

    /// Lay MSDUs while the plane lets a buffer be lent and the book has one, `most` of the
    /// stream in all. The cycles of a frame are those of the loan, the copy and the lay.
    fn lay(
        &mut self,
        access: &mut OpenMac,
        timer: &(impl Timer + SettleCounter),
        seen: &mut Seen<'_>,
        laying: &mut Source<'_>,
        most: u16,
    ) -> Result<(), Failure> {
        while seen.tally.laid < most {
            let now = timer.now();
            let (took, cycles) = self.with_transmit(access, timer, seen, |tx, _| {
                let began = timer.sample();
                let took = laying.lay(tx, now);
                (took, timer.sample().since(began))
            });
            match took {
                Took::Laid => {}
                // It is offered again after the next chain's end.
                Took::Waits => break,
                Took::Refused => return Err((tx_phase::STREAM, 2)),
            }
            laying.cycles.add(cycles);
            seen.tally.laid = seen.tally.laid.saturating_add(1);
        }
        Ok(())
    }
}
