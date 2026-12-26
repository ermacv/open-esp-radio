//! The plane over the transmit book and a model of the book's device: the
//! product's path of a frame, from the plane's lay through the book's
//! publication and the device's chain to the settlement that hands the
//! record back to the plane. The model's port lends the rates and the gate
//! alone; the frames go through the book.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::{NonZeroU8, NonZeroU16};
use core::task::{Context, Poll, Waker};

use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::ethernet::{EthernetHeader, HEADER_LEN};
use oer_protocols_ieee802_wire::{EtherType, Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::life::left_as_it_stands;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregateEnd, Air as AirOfEnd, AmpduRate, BackoffDraw, BackoffSource, BlockAckReport,
    ByCategory, ByContender, ChainKey, Channel, ChannelWidth, Contention, EdcaParameterSet,
    FrameRoom, FrontLength, GateNow, HardwareIs, Ieee80211Capabilities, InterfaceRole, Laying,
    LayingBlock, NoBuffer, NotLaid, OpenGate, PairwiseAt, PhyRate, PortBase, PortPools, PortRate,
    PortRates, Ppdu, Protection, Publish, Published, QueueNow, RadioPort, RegulatedChannel,
    RemainingLifetime, RetryPlan, RetryStage, Seal, Sent, SentOf, Settlement, SingleEnd,
    SingleResponse, StartPoll, Station, SupportedChannel, SupportedEdca, TxContender, TxOutcome,
    TxPort, TxTypes, Waiting,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::events::{AggregateSettled, DataEvent};
use oer_protocols_ieee80211_core_datapath::names::QueueOf;
use oer_protocols_ieee80211_core_datapath::plane::{
    AggregateRates, BssData, DataPlane, Form, HtLimits, NewLink, Order, PeerLink, PlanRates,
    PlaneRoom, PpduPlan, Publishing, Starting, TxWindow,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::{AggregatePlan, Frame, SinglePlan};
use oer_protocols_ieee80211_testing_model::{MODEL_PLACES, ModelCaps, ModelPort, StationModel};
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::data::{
    DataHeaderTemplate, IEEE80211_QOS_DATA_HEADER_LEN, LLC_SNAP_HEADER_LEN, PeerQos,
};
use oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet;
use oer_protocols_ieee80211_wire::frame::{FrameControlFields, FrameProtection, sequence_control};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_radio_contracts_installation::Mint;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::{
    AirIs, Block, Book, Chain, Device, DeviceTypes, Ended as ChainEnded, Free, Laid, Linked,
    Linking, Port as BookPort, Room, Settled as ChainSettled,
};

const STATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 1]);
const ACCESS_POINT: Eui48 = Eui48::new([2, 0, 0, 0, 0, 2]);
const DESTINATION: Eui48 = Eui48::new([2, 0, 0, 0, 0, 0x10]);
const PAYLOAD: usize = 100;
const BE: WmmUserPriority = WmmUserPriority::UP0;
const BEST_EFFORT: WmmAccessCategory = WmmAccessCategory::BestEffort;
/// The queue of every frame here.
const QUEUE: TxList<1> = QueueId::of_tid(BE).list();
/// The same, as the plane names it.
const OF_PEER: QueueOf<Station, 1> = QueueOf::of_tid(BE);
/// What goes of a peer whose link is open.
const OPEN: Order = Order {
    form: Form::Fits,
    key: None,
};
/// The place of the peer's key, which it has none of.
const PLACE: ChainKey = ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST));
/// A QoS data front without CCMP: the QoS header and LLC/SNAP.
const OPEN_FRONT: usize = IEEE80211_QOS_DATA_HEADER_LEN + LLC_SNAP_HEADER_LEN;

/// The octets of MSDU `tag`'s body.
fn body(tag: u8) -> Vec<u8> {
    (0..PAYLOAD).map(|octet| octet as u8 ^ tag).collect()
}

/// The Ethernet frame of MSDU `tag`.
fn ethernet(tag: u8) -> Vec<u8> {
    let header = EthernetHeader {
        destination: DESTINATION,
        source: STATION,
        ether_type: EtherType::IPV4,
    };
    [&header.to_bytes()[..], &body(tag)].concat()
}

fn sequence(frame: &[u8]) -> u16 {
    SequenceNumber::from_sequence_control(sequence_control(frame).unwrap()).get()
}

fn retried(frame: &[u8]) -> bool {
    FrameControlFields::from_bytes(*frame.first_chunk::<2>().unwrap()).retry()
}

/// The book's buffers, of `BYTES` octets each.
const BUFFERS: usize = 8;
const BYTES: usize = 256;
/// The engine's queues: a TID each.
const TIDS: usize = TxList::<1>::COUNT;
/// A hardware queue an access category.
const QUEUES: usize = 4;

/// The hardware queue of `category`.
fn queue_of(category: WmmAccessCategory) -> Index<QUEUES> {
    Index::new(category as usize).expect("four hardware queues")
}

/// What the peer acknowledged of a chain, by the frames' sequence numbers
/// from zero, a single by the first bit.
#[derive(Clone, Copy, Debug)]
struct Answered(u64);

/// The air of every end in the model.
const AIR: AirOfEnd = AirOfEnd {
    transmissions: NonZeroU16::MIN,
    rate: PhyRate::Legacy(LegacyRate::Ofdm24M),
};

/// How a chain of `ppdu` ended, the peer answering it as `answered` says.
fn ended<S, A>(ppdu: Ppdu<S, A>, Answered(acked): Answered) -> Sent<S, A, (), (), ()> {
    match ppdu {
        Ppdu::Single(plan) => Sent::Single {
            plan,
            outcome: TxOutcome::Ended(if acked & 1 == 1 {
                SingleEnd::Delivered {
                    air: AIR,
                    response: SingleResponse::Ack(()),
                }
            } else {
                SingleEnd::AckTimeout(AIR)
            }),
        },
        Ppdu::Aggregate(plan) => Sent::Aggregate {
            plan,
            outcome: TxOutcome::Ended(if acked == 0 {
                AggregateEnd::AckTimeout(AIR)
            } else {
                AggregateEnd::Delivered {
                    air: AIR,
                    report: BlockAckReport::new(SequenceNumber::ZERO, acked),
                    ack: (),
                }
            }),
        },
    }
}

/// A hardware queue in the model: free, a chain on the air, or a chain
/// ended with what the peer acknowledged. A chain holds the value the book
/// gave it.
enum Queue<C, S, A> {
    Free,
    OnAir(C, Ppdu<S, A>),
    Ended(C, Ppdu<S, A>, Answered),
}

/// The device's model: its buffers' bytes and lengths, its hardware
/// queues, and each chain's frames as they went.
struct Model<C, S, A> {
    buffers: [[u8; BYTES]; BUFFERS],
    lengths: [usize; BUFFERS],
    queues: [Queue<C, S, A>; QUEUES],
    sent: Vec<Vec<Vec<u8>>>,
    /// Each chain's remaining lifetime as it started, in TU.
    lifetimes: Vec<u16>,
}

impl<C, S, A> Model<C, S, A> {
    fn new() -> Self {
        Self {
            buffers: [[0; BYTES]; BUFFERS],
            lengths: [0; BUFFERS],
            queues: core::array::from_fn(|_| Queue::Free),
            sent: Vec::new(),
            lifetimes: Vec::new(),
        }
    }

    /// The chain on `category`'s hardware queue ends, the peer
    /// acknowledging the frames of `acked`.
    fn end(&mut self, category: WmmAccessCategory, acked: u64) {
        let queue = queue_of(category).slot(&mut self.queues);
        let Queue::OnAir(chain, ppdu) = core::mem::replace(queue, Queue::Free) else {
            panic!("a chain is on the air");
        };
        *queue = Queue::Ended(chain, ppdu, Answered(acked));
    }

    /// The bytes of the frame in `buffer`.
    fn frame(&self, buffer: Index<BUFFERS>) -> Vec<u8> {
        buffer.entry(&self.buffers)[..buffer.read(&self.lengths)].to_vec()
    }
}

struct FreeView<'d, C, S, A>(&'d mut Model<C, S, A>, Index<QUEUES>);
struct LinkedView<'d, C, S, A>(
    &'d mut Model<C, S, A>,
    Index<QUEUES>,
    Vec<Index<BUFFERS>>,
    Ppdu<S, A>,
);
struct EndedView<'d, C, S, A>(&'d mut Model<C, S, A>, Index<QUEUES>);

impl<C, S, A> DeviceTypes for Model<C, S, A> {
    type Ack = ();
    type BlockAck = ();
    type Denial = ();
    type Memory = Vec<u8>;
    type Laid = ();
}

impl<C: Copy, S: Copy, A: Copy> Device<BUFFERS, BYTES, QUEUES, C, S, A> for Model<C, S, A> {
    type Free<'d>
        = FreeView<'d, C, S, A>
    where
        C: 'd,
        S: 'd,
        A: 'd;
    type Ended<'d>
        = EndedView<'d, C, S, A>
    where
        C: 'd,
        S: 'd,
        A: 'd;

    fn air_is(&self, hardware: Index<QUEUES>) -> AirIs<C> {
        match hardware.entry(&self.queues) {
            Queue::Free => AirIs::Free,
            Queue::OnAir(chain, _) => AirIs::Sending(*chain),
            Queue::Ended(chain, ..) => AirIs::Ended(*chain),
        }
    }

    fn free(&mut self, hardware: Index<QUEUES>) -> Option<FreeView<'_, C, S, A>> {
        matches!(hardware.entry(&self.queues), Queue::Free).then(|| FreeView(self, hardware))
    }

    /// A chain on the air ends only by [`Model::end`].
    fn ended(&mut self) -> Option<EndedView<'_, C, S, A>> {
        let hardware = Index::every()
            .find(|at: &Index<QUEUES>| matches!(at.entry(&self.queues), Queue::Ended(..)))?;
        Some(EndedView(self, hardware))
    }

    fn lay<I: InterfaceRole>(
        &mut self,
        buffer: Index<BUFFERS>,
        memory: &mut Vec<u8>,
        _seal: Seal,
        length: Length<BYTES>,
    ) {
        buffer.slot(&mut self.buffers).copy_from_slice(memory);
        *buffer.slot(&mut self.lengths) = length.get();
    }

    fn rewrite(
        &mut self,
        (buffer, ()): (Index<BUFFERS>, ()),
        memory: &mut Vec<u8>,
        write: impl FnOnce(&mut [u8]),
    ) {
        let length = buffer.read(&self.lengths);
        write(&mut memory[..length]);
        buffer.slot(&mut self.buffers).copy_from_slice(memory);
    }
}

impl<'d, C, S: Copy, A: Copy> Free<BUFFERS, C, S, A> for FreeView<'d, C, S, A> {
    type Linked = LinkedView<'d, C, S, A>;
    type Linking = LinkedView<'d, C, S, A>;
    type Laid = ();
    type Memory = Vec<u8>;

    fn link_single(
        self,
        frame: Laid<'_, Vec<u8>, (), BUFFERS>,
        plan: &S,
    ) -> LinkedView<'d, C, S, A> {
        LinkedView(self.0, self.1, vec![frame.at], Ppdu::Single(*plan))
    }

    fn link_aggregate(
        self,
        first: Laid<'_, Vec<u8>, (), BUFFERS>,
        _next: Option<Index<BUFFERS>>,
        plan: &A,
    ) -> LinkedView<'d, C, S, A> {
        LinkedView(self.0, self.1, vec![first.at], Ppdu::Aggregate(*plan))
    }
}

impl<C, S, A> Linking<BUFFERS> for LinkedView<'_, C, S, A> {
    type Linked = Self;
    type Laid = ();
    type Memory = Vec<u8>;

    fn frame(&mut self, frame: Laid<'_, Vec<u8>, (), BUFFERS>, _next: Option<Index<BUFFERS>>) {
        self.2.push(frame.at);
    }

    fn linked(self) -> Self {
        self
    }
}

impl<'d, C, S, A> Linked<C> for LinkedView<'d, C, S, A> {
    fn start<K: Ieee80211Capabilities>(
        self,
        chain: C,
        _key: Option<ChainKey>,
        _contention: Contention<K>,
        lifetime: RemainingLifetime,
    ) {
        let Self(model, hardware, frames, ppdu) = self;
        let sent = frames.iter().map(|at| model.frame(*at)).collect();
        model.sent.push(sent);
        model.lifetimes.push(lifetime.time_units().get());
        *hardware.slot(&mut model.queues) = Queue::OnAir(chain, ppdu);
    }
}

impl<'d, C, S, A> ChainEnded<C> for EndedView<'d, C, S, A> {
    type Sent = Sent<S, A, (), (), ()>;

    fn settle(self) -> Option<ChainSettled<C, Self::Sent>> {
        let Self(model, hardware) = self;
        let Queue::Ended(chain, ppdu, answered) =
            core::mem::replace(hardware.slot(&mut model.queues), Queue::Free)
        else {
            panic!("the view is of an ended chain")
        };
        Some(ChainSettled {
            chain,
            sent: ended(ppdu, answered),
        })
    }
}

/// The plans of the plane's chains on the model's capabilities.
type Plans<'id> = (SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>);
/// The device's model carrying the book's value of a chain of the plane's
/// plans.
type Chips<'id> =
    Model<Chain<TxList<1>>, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>>;

/// The plane's transmit side: the book and the device lent together, with
/// the capabilities and the layout of the model's installation.
struct Transmit<'a, 'id> {
    book: BookPort<'a, TxList<1>, Frame, Chips<'id>, BUFFERS, QUEUES, TIDS>,
    brand: PhantomData<Plans<'id>>,
}

impl<'id> PortBase<'id> for Transmit<'_, 'id> {
    type Caps = ModelCaps;
    type Layout = StationModel;
}

impl TxTypes for Transmit<'_, '_> {
    type Room = Room<Vec<u8>, BUFFERS>;
    type Block = Block<Vec<u8>, BUFFERS>;
    type Ack = ();
    type BlockAck = ();
    type Denial = ();
}

impl<'id>
    TxPort<
        TxList<1>,
        Frame,
        SinglePlan<'id, ModelCaps>,
        AggregatePlan<'id, ModelCaps>,
        BYTES,
        BUFFERS,
    > for Transmit<'_, 'id>
{
    fn lend(&mut self, queue: TxList<1>, front: FrontLength) -> Result<Self::Room, NoBuffer> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::lend(
            &mut self.book,
            queue,
            front,
        )
    }

    fn lay<I: InterfaceRole, T>(
        &mut self,
        room: Self::Room,
        write: impl FnOnce(TxList<1>, &mut [u8]) -> Result<Laying<Frame, BYTES>, T>,
    ) -> Result<(), NotLaid<T>> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::lay::<I, T>(
            &mut self.book,
            room,
            write,
        )
    }

    fn unused(&mut self, room: Self::Room) {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::unused(
            &mut self.book,
            room,
        );
    }

    fn lend_block(&mut self) -> Result<Self::Block, NoBuffer> {
        TxPort::<
            TxList<1>,
            Frame,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            BYTES,
            BUFFERS,
        >::lend_block(&mut self.book)
    }

    fn lay_block<I: InterfaceRole, T>(
        &mut self,
        queue: TxList<1>,
        block: Self::Block,
        length: Length<BYTES>,
        write: impl FnOnce(&mut [u8]) -> Result<LayingBlock<Frame>, T>,
    ) -> Result<(), T> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::lay_block::<I, T>(
            &mut self.book,
            queue,
            block,
            length,
            write,
        )
    }

    fn block_unused(&mut self, block: Self::Block) {
        TxPort::<
            TxList<1>,
            Frame,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            BYTES,
            BUFFERS,
        >::block_unused(&mut self.book, block);
    }

    fn buffers_free(&self) -> Length<BUFFERS> {
        TxPort::<
            TxList<1>,
            Frame,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            BYTES,
            BUFFERS,
        >::buffers_free(&self.book)
    }

    fn rooms_out(&self) -> Length<BUFFERS> {
        TxPort::<
            TxList<1>,
            Frame,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            BYTES,
            BUFFERS,
        >::rooms_out(&self.book)
    }

    fn disown(&mut self, queue: TxList<1>) {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::disown(
            &mut self.book,
            queue,
        );
    }

    fn publish<K: Ieee80211Capabilities>(
        &mut self,
        queue: TxList<1>,
        publication: &mut impl Publish<
            Frame,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            K,
        >,
    ) -> Published<Frame> {
        self.book.publish(queue, publication)
    }

    fn settle<T: Settlement<Frame>>(
        &mut self,
        ended: impl FnOnce(
            TxList<1>,
            SentOf<Self, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>>,
        ) -> T,
    ) -> Option<T> {
        self.book.settle(ended)
    }

    fn queue(&self, queue: TxList<1>) -> QueueNow<BUFFERS> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::queue(
            &self.book,
            queue,
        )
    }

    fn air(&self, contender: TxContender) -> HardwareIs {
        TxPort::<
            TxList<1>,
            _,
            SinglePlan<'id, ModelCaps>,
            AggregatePlan<'id, ModelCaps>,
            BYTES,
            BUFFERS,
        >::air(&self.book, contender)
    }

    fn withdraw(&mut self, queue: TxList<1>) -> Option<Frame> {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::withdraw(
            &mut self.book,
            queue,
        )
    }

    fn rewrite(&mut self, queue: TxList<1>, write: impl FnMut(&mut Frame, Waiting<'_>)) {
        TxPort::<_, _, SinglePlan<'id, ModelCaps>, AggregatePlan<'id, ModelCaps>, BYTES, BUFFERS>::rewrite(
            &mut self.book,
            queue,
            write,
        )
    }
}

/// One rate a kind: the single's at 24 Mb/s, the aggregate's at HT MCS 7.
struct Rates<'id> {
    single: PortRate<'id, ModelCaps>,
    aggregate: AmpduRate<'id, ModelCaps>,
}

impl<'id> PlanRates<'id, ModelCaps, 1> for Rates<'id> {
    fn single(&mut self, _plan: PpduPlan<1>) -> RetryPlan<PortRate<'id, ModelCaps>> {
        RetryPlan::new(RetryStage {
            rate: self.single,
            transmissions: NonZeroU8::MIN,
            protection: Protection::None,
        })
    }

    fn aggregate(&mut self, _plan: PpduPlan<1>) -> Option<AggregateRates<'id, ModelCaps>> {
        Some(AggregateRates {
            rate: self.aggregate,
        })
    }
}

struct NoBackoff;

impl BackoffSource for NoBackoff {
    fn draw(&mut self) -> BackoffDraw {
        BackoffDraw(0)
    }
}

/// How the aggregate settled.
#[derive(Default)]
struct Told(Option<AggregateSettled>);

impl EventSink<DataEvent> for Told {
    fn event(&mut self, event: DataEvent) {
        if let DataEvent::AggregateSettled(settled) = event {
            self.0 = Some(settled);
        }
    }
}

/// The plane linked under an agreement of eight, over the book.
struct Bench<'b, 'g, 'id> {
    plane: DataPlane<'b, ModelCaps, (), Station, 1>,
    tx: Transmit<'b, 'id>,
    rates: Rates<'id>,
    gate: OpenGate<'g, 'id>,
}

impl Bench<'_, '_, '_> {
    /// The book lends a buffer, MSDU `tag` is written there and the plane lays it at `now`.
    fn lay(&mut self, tag: u8, now: Instant) {
        let front = self
            .plane
            .may_lend(&self.tx, &QueueSet::ALL, OF_PEER)
            .unwrap();
        let mut room = self.tx.lend(QUEUE, front).unwrap();
        assert_eq!(self.tx.rooms_out().get(), 1);
        let frame = ethernet(tag);
        room.octets()[front.get() - HEADER_LEN..][..frame.len()].copy_from_slice(&frame);
        let payload = Length::<PAYLOAD>::new(PAYLOAD).unwrap();
        let laid = self.plane.lay(
            &mut self.tx,
            OF_PEER.peer(),
            room,
            payload,
            now,
            (PLACE, || None),
        );
        assert_eq!(laid, Ok(()));
        assert_eq!(self.tx.rooms_out().get(), 0);
    }

    /// The plane publishes at `now`: the frames of the chain that went.
    fn publish(&mut self, now: Instant) -> Vec<Vec<u8>> {
        let went = self.plane.publish(
            &mut self.tx,
            &self.gate,
            |_| Some(OPEN),
            QueueSet::first,
            Starting {
                now,
                rates: &mut self.rates,
                draws: &mut NoBackoff,
            },
            &mut (),
        );
        assert_eq!(went, Publishing::Went);
        assert_eq!(
            self.tx.air(TxContender::Category(BEST_EFFORT)),
            HardwareIs::Out
        );
        self.tx.book.device.sent.last().unwrap().clone()
    }

    /// The chain on the air ends, the peer acknowledging the frames of
    /// `acked`, and the plane settles it at `now`: how an aggregate did.
    fn settle(&mut self, acked: u64, now: Instant) -> Option<AggregateSettled> {
        self.tx.book.device.end(BEST_EFFORT, acked);
        let mut told = Told::default();
        let ended = self
            .plane
            .completed(&mut self.tx, now, &mut self.rates, &mut told);
        assert_eq!(ended.map(|ended| ended.queue), Some(QueueId::of_tid(BE)));
        assert_eq!(
            self.tx.air(TxContender::Category(BEST_EFFORT)),
            HardwareIs::Free
        );
        told.0
    }

    /// The frames the book holds.
    fn held(&self) -> usize {
        self.tx.queue(QUEUE).laid.get()
    }
}

/// An open QoS link whose MSDUs live 100 ms, each of an aggregate's members
/// retried three times.
fn link() -> (BssData<ModelCaps>, NewLink) {
    let lifetimes = ByCategory::from_fn(|category| match category {
        BEST_EFFORT => Duration::from_millis(100),
        _ => EdcaParameterSet::DEFAULT_MSDU_LIFETIME,
    });
    let set = EdcaParameterSet::new(WmmParameterSet::WMM_DEFAULT, lifetimes);
    let bss = BssData {
        edca: SupportedEdca::new(set).unwrap(),
        ..BssData::unknown()
    };
    let individual = |address| IndividualAddress::new(address).unwrap();
    let link = NewLink {
        data: PeerLink {
            header: DataHeaderTemplate::to_access_point(
                OwnAddress::new(individual(STATION)),
                Bssid::new(individual(ACCESS_POINT)).unwrap(),
                PeerQos::Qos,
                LinkProtection::Open,
            ),
            retry: Some(AggregateRetry { attempts: 3 }),
            ht: Some(HtLimits {
                spacing: MinimumMpduStartSpacing::NoRestriction,
                max_length: oer_protocols_ieee80211_wire::ampdu::PsduOctets::new(65_535),
            }),
            windows: [None; 8],
            management: FrameProtection::Unprotected,
            sleeps: Duration::ZERO,
        },
        first: SequenceNumber::ZERO,
    };
    (bss, link)
}

/// Run `body` over the plane and the book, on a model installation whose
/// radio runs and whose gate is open.
fn over_the_book(body: impl for<'b, 'g, 'id> FnOnce(Bench<'b, 'g, 'id>)) {
    let channel = SupportedChannel::<ModelCaps>::new(
        oer_protocols_radio_regulatory::TEST_DOMAIN
            .permit(RegulatedChannel::from(
                Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap(),
            ))
            .unwrap(),
    )
    .unwrap();
    let future = core::pin::pin!(left_as_it_stands(
        async |mint: Mint<'_, PortPools<StationModel>>| {
            let install = mint.into_pools();
            let mut port = ModelPort::<'_, StationModel, MODEL_PLACES, Frame, TxList<1>>::new(
                install.key,
                channel,
            );
            let mut cx = Context::from_waker(Waker::noop());
            let starting = port.start(install.stopped, channel, Instant::EPOCH);
            let Ok(StartPoll::Running(_running, live)) =
                port.poll_start(starting, &mut cx, Instant::EPOCH)
            else {
                panic!("the model starts at once");
            };
            let mut gate = install.gate;
            if let GateNow::Shut(shut) = gate.now() {
                let _open = shut.open(&mut port, &live);
            }
            let GateNow::Open(gate) = gate.now() else {
                panic!("the gate is open");
            };
            let ht = HtRate::new(
                HtMcs::new(7).unwrap(),
                PpduBandwidth::Mhz20,
                HtGuardInterval::Normal,
            );
            let rates = Rates {
                single: port.rate(PhyRate::Legacy(LegacyRate::Ofdm24M)).unwrap(),
                aggregate: port
                    .ampdu_rate(port.rate(PhyRate::Ht(ht.unwrap())).unwrap())
                    .unwrap(),
            };
            let mut place = MaybeUninit::uninit();
            let hardware = ByContender {
                categories: ByCategory::from_fn(queue_of),
                beacon: queue_of(WmmAccessCategory::Voice),
            };
            let book = Book::<TxList<1>, Frame, Vec<u8>, (), BUFFERS, QUEUES, TIDS>::place(
                &mut place, hardware,
            );
            for at in Index::<BUFFERS>::every() {
                book.give(at, vec![0; BYTES]);
            }
            let mut device = Chips::new();
            let tx = Transmit {
                book: BookPort {
                    book,
                    device: &mut device,
                },
                brand: PhantomData,
            };
            let (bss, link) = link();
            let mut peers = PlaneRoom::EMPTY;
            let mut plane = DataPlane::new(&mut peers, bss);
            plane.link(OF_PEER.peer(), link, ());
            plane.agreement(
                OF_PEER,
                TxWindow::new(SequenceNumber::ZERO, BlockAckWindow::constant::<8>()),
            );
            body(Bench {
                plane,
                tx,
                rates,
                gate,
            });
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(future.poll(&mut cx), Poll::Ready(())));
}

/// Two MSDUs laid by the plane go in one aggregate through the book and
/// the device, their bytes the plane's MPDUs; the first acknowledged leaves
/// the book, the second is kept, marked Retry where it lies and sent again
/// alone, and its acknowledgement empties the book. Each chain starts with
/// the largest remaining lifetime among its frames: the newer frame's.
#[test]
fn msdus_go_from_the_plane_through_the_book_and_their_records_come_back() {
    over_the_book(|mut bench| {
        // The link's lifetime is 100 ms (100 000 µs). The first MSDU is
        // admitted at 1 µs, the second 40 TU later; the chain starts 60 TU
        // after the first, its retry 90 TU after it.
        let tu = |units: u64| Instant::from_micros(1 + units * 1024);
        bench.lay(1, tu(0));
        bench.lay(2, tu(40));
        assert_eq!(bench.held(), 2, "the book holds both");

        let chain = bench.publish(tu(60));
        assert_eq!(chain.len(), 2, "one aggregate of both");
        assert_eq!(
            bench.tx.book.device.lifetimes,
            [78],
            "the aggregate starts with its newer frame's 100 000 - 20 × 1 024 µs rounded up, \
             not the older's 38 TU"
        );
        for (frame, (tag, number)) in chain.iter().zip([(1, 0), (2, 1)]) {
            // A QoS data frame, its number, LLC/SNAP and the MSDU's body.
            assert_eq!(frame[0], 0x88);
            assert_eq!(sequence(frame), number);
            assert!(!retried(frame));
            assert_eq!(frame[OPEN_FRONT..], body(tag));
        }

        // The peer acknowledges the first: it leaves; the second is kept.
        let settled = bench.settle(0b01, tu(60)).unwrap();
        assert_eq!((settled.acknowledged, settled.retried), (1, 1));
        assert_eq!(bench.held(), 1, "the kept frame waits");

        // It goes again alone, marked Retry, under its own number.
        let again = bench.publish(tu(90));
        assert_eq!(again.len(), 1);
        assert!(retried(&again[0]));
        assert_eq!(sequence(&again[0]), 1);
        assert_eq!(again[0][OPEN_FRONT..], chain[1][OPEN_FRONT..]);
        assert_eq!(
            bench.tx.book.device.lifetimes,
            [78, 48],
            "its retry starts with what the frame has left: 100 000 - 50 × 1 024 µs rounded up"
        );
        assert!(bench.settle(0b1, tu(90)).is_none(), "a single MPDU");
        assert_eq!(bench.held(), 0, "the book is empty");
    });
}

/// A partial BlockAck that acknowledges the third frame of three: the two
/// before it are kept, neighbours, and stay at the front in the order they
/// went; an MSDU laid after the settlement follows them, and the next
/// aggregate carries the three in that order under their own numbers.
#[test]
fn two_frames_kept_before_an_acknowledged_one_go_again_first_in_their_order() {
    over_the_book(|mut bench| {
        let now = Instant::from_micros(1);
        for tag in 1..=3 {
            bench.lay(tag, now);
        }
        let chain = bench.publish(now);
        assert_eq!(chain.len(), 3, "one aggregate of the three");

        // The peer acknowledges the third alone: the first two are kept.
        let settled = bench.settle(0b100, now).unwrap();
        assert_eq!((settled.acknowledged, settled.retried), (1, 2));
        bench.lay(4, now);
        assert_eq!(bench.held(), 3);

        let again = bench.publish(now);
        let seen: Vec<_> = again
            .iter()
            .map(|frame| (sequence(frame), retried(frame)))
            .collect();
        assert_eq!(seen, [(0, true), (1, true), (3, false)]);
        assert_eq!(again[0][OPEN_FRONT..], chain[0][OPEN_FRONT..]);
        assert_eq!(again[1][OPEN_FRONT..], chain[1][OPEN_FRONT..]);
        assert_eq!(again[2][OPEN_FRONT..], body(4));

        // Its numbers are 0, 1 and 3.
        bench.settle(0b1011, now).unwrap();
        assert_eq!(bench.held(), 0, "the book is empty");
    });
}
