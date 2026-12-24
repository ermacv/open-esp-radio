//! What a station's controller gives its engine, in the order it gives it, and what each came to.
//!
//! A command goes with the one ticket of its kind ([`StationTickets`]), and its end brings that
//! ticket back: so a controller has one command of a kind on its way and no more, and no place here
//! can be asked to hold two. A command is taken in every state of the data. That is its acceptance: behind it
//! stands one end, also where nothing goes any more.
//!
//! The pump takes the commands from their lane ([`Engine::command`](super::Engine::command)) and
//! gives the ends up ([`Engine::ended`](super::Engine::ended)) behind each section.

use core::marker::PhantomData;

use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{
    FrameRoom, LayingBlock, ManagementTxPlan, PhyRate, PortBase, Seal, Station, TxResponse, TxTypes,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::AgreementAsk;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpKeyId};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use super::part::{Asked, Both, Data, Part, StationParts, empty};
use super::{EnginePort, Hold};
use crate::names::PeerOf;
use crate::numbers::Drawn;
use crate::own::{Fate, Lane, Manner, OwnKind};
use crate::plane::{FCS_LEN, TxWindow};
use crate::record::{Frame, LinkSerial, PacketNumberOf, What};

/// What a frame of a controller's is. Its access category, its answer and where its numbers come
/// from follow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameClass {
    /// A Probe Request to everybody, which nobody acknowledges.
    Probe,
    /// A management frame to one station.
    Management,
    /// EAPOL of this user priority, in Data for a peer with QoS or without.
    Eapol(WmmUserPriority, PeerQos),
    /// A Null, which says whether the station sleeps.
    Null,
}

impl FrameClass {
    /// Where the frame lies in the port, for a link whose peer is of `link`. What goes in one row
    /// of packet numbers with data lies among that data: their receiver has one counter for it
    /// (IEEE Std 802.11-2024, 12.5.2.4.4). For a peer with QoS that is a TID's, and for one
    /// without it all of its data, which lies in one list.
    const fn lane(self, link: Option<PeerQos>) -> Lane {
        match (self, link) {
            (Self::Eapol(priority, PeerQos::Qos), _) => Lane::Tid(priority),
            (Self::Eapol(_, PeerQos::NonQos), Some(PeerQos::NonQos)) => {
                Lane::Tid(WmmUserPriority::UP0)
            }
            // Data without QoS to a peer that has it is in none of its TIDs.
            (Self::Eapol(priority, PeerQos::NonQos), Some(PeerQos::Qos) | None) => {
                Lane::Own(priority.access_category())
            }
            (Self::Probe | Self::Management | Self::Null, _) => Lane::Own(WmmAccessCategory::Voice),
        }
    }

    const fn response(self) -> TxResponse {
        match self {
            Self::Probe => TxResponse::None,
            Self::Management | Self::Eapol(..) | Self::Null => TxResponse::Ack,
        }
    }

    /// The octets of its MAC header.
    const fn header(self) -> usize {
        match self {
            Self::Eapol(_, PeerQos::Qos) => QOS_HEADER_LEN,
            Self::Eapol(_, PeerQos::NonQos) | Self::Probe | Self::Management | Self::Null => {
                HEADER_LEN
            }
        }
    }
}

/// The MAC header of a management frame and of Data without QoS, with the three addresses that a
/// station's frames have (IEEE Std 802.11-2024, 9.2.3).
const HEADER_LEN: usize = 24;
/// The same with a QoS Control field.
const QOS_HEADER_LEN: usize = HEADER_LEN + 2;
/// Where the Sequence Control field lies in either.
const SEQUENCE_CONTROL: usize = 22;

/// How a controller wants its frame to go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameOrder {
    pub class: FrameClass,
    /// Under the pairwise key: the MPDU has room for the CCMP header behind its MAC header.
    pub sealed: FrameProtection,
    pub plan: ManagementTxPlan,
    /// From this moment on it does not go.
    pub until: Instant,
}

/// A frame of a controller's: an MPDU without its numbers and in the clear, in a block of the port.
pub struct GivenFrame<B> {
    block: B,
    length: Length<{ u16::MAX as usize }>,
    order: FrameOrder,
}

impl<B: FrameRoom> GivenFrame<B> {
    /// The frame that `write` encodes in `block`, whose octets it says.
    ///
    /// # Errors
    ///
    /// The block, unused: `write` encoded nothing, or no frame of its class.
    pub fn encode(
        mut block: B,
        order: FrameOrder,
        write: impl FnOnce(&mut [u8]) -> Option<usize>,
    ) -> Result<Self, B> {
        let ccmp = match order.sealed {
            FrameProtection::Unprotected => 0,
            FrameProtection::Protected => CCMP_HEADER_LEN,
        };
        let least = order.class.header().saturating_add(ccmp);
        let octets = block.octets();
        let room = octets.len();
        let length = write(octets).filter(|length| (least..=room).contains(length));
        match length.and_then(|length| Length::new(length).ok()) {
            Some(length) => Ok(Self {
                block,
                length,
                order,
            }),
            None => Err(block),
        }
    }

    /// Its octets.
    pub fn mpdu(&mut self) -> &[u8] {
        let length = self.length.get();
        match self.block.octets().get(..length) {
            Some(mpdu) => mpdu,
            // It is no longer than its block ([`Self::encode`]).
            None => &[],
        }
    }

    pub const fn order(&self) -> &FrameOrder {
        &self.order
    }

    /// Its block, the frame thrown away.
    pub fn into_block(self) -> B {
        self.block
    }
}

/// What becomes of a TID whose agreement was asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Agreed {
    /// The peer granted this window.
    Window(BlockAckWindow),
    /// There is none, or it ended.
    Nothing,
}

/// The kinds of a station's commands: a ticket each, so its lane has as many cells.
pub const STATION_COMMANDS: usize = 3;

/// The kind of [`StationCommand::Frame`].
pub enum Frames {}
/// The kind of [`StationCommand::Ask`].
pub enum Asks {}
/// The kind of [`StationCommand::Agreement`].
pub enum Windows {}

/// The ticket `T` of a station's lane that commands of the kind `W` go with.
///
/// A lane has one of a kind: they are named from all of its tickets at once
/// ([`StationTickets::of`]).
pub struct TicketOf<W, T>(T, PhantomData<fn() -> W>);

impl<W, T> TicketOf<W, T> {
    const fn new(ticket: T) -> Self {
        Self(ticket, PhantomData)
    }
}

/// The tickets of a station's lane, a kind each.
pub struct StationTickets<T> {
    pub frame: TicketOf<Frames, T>,
    pub ask: TicketOf<Asks, T>,
    pub agreement: TicketOf<Windows, T>,
}

impl<T> StationTickets<T> {
    /// Name every ticket of a lane.
    pub fn of([frame, ask, agreement]: [T; STATION_COMMANDS]) -> Self {
        Self {
            frame: TicketOf::new(frame),
            ask: TicketOf::new(ask),
            agreement: TicketOf::new(agreement),
        }
    }

    /// All of them again, for the lane's reunion.
    pub fn into_lane(self) -> [T; STATION_COMMANDS] {
        [self.frame.0, self.ask.0, self.agreement.0]
    }
}

/// A command of a station's controller, with its ticket.
pub enum StationCommand<T, B> {
    /// Send this frame.
    Frame(TicketOf<Frames, T>, GivenFrame<B>),
    /// Ask the access point for an agreement. The TID is sent nothing until its
    /// [`Self::Agreement`].
    Ask(TicketOf<Asks, T>, AgreementAsk),
    /// The negotiation of the TID ended so, or its agreement: its data goes on. It is said at every
    /// end of a negotiation, refused, unanswered and not delivered too.
    Agreement(TicketOf<Windows, T>, WmmUserPriority, Agreed),
}

/// What of a command lies in a lane beside its ticket.
pub enum StationWord<B> {
    Frame(GivenFrame<B>),
    Ask(AgreementAsk),
    Agreement(WmmUserPriority, Agreed),
}

impl<T, B> StationCommand<T, B> {
    /// The command parted, as it goes through a lane.
    pub fn part(self) -> (T, StationWord<B>) {
        match self {
            Self::Frame(ticket, frame) => (ticket.0, StationWord::Frame(frame)),
            Self::Ask(ticket, ask) => (ticket.0, StationWord::Ask(ask)),
            Self::Agreement(ticket, tid, agreed) => (ticket.0, StationWord::Agreement(tid, agreed)),
        }
    }

    /// The same behind the lane, which gives a ticket and a word out as they went in: the word says
    /// of which kind the ticket is. It is the lane's alone to join what it parted.
    pub fn join((ticket, word): (T, StationWord<B>)) -> Self {
        match word {
            StationWord::Frame(frame) => Self::Frame(TicketOf::new(ticket), frame),
            StationWord::Ask(ask) => Self::Ask(TicketOf::new(ticket), ask),
            StationWord::Agreement(tid, agreed) => {
                Self::Agreement(TicketOf::new(ticket), tid, agreed)
            }
        }
    }
}

/// Why a frame was not sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unsent {
    /// The interface's data does not flow.
    Stopped,
    /// Its link ended, or it needs one and there was none.
    NoLink,
    /// It is to be sealed and there is no key, or no packet number left.
    NoKey,
    /// Its time was over before the air took it, or the channel does not carry its rate.
    Over,
}

/// What a frame came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameEnd {
    /// Its receiver acknowledged it, or it asks nobody to.
    Delivered,
    /// It went, and nobody acknowledged it; or whether it went is not known.
    NotAcknowledged,
    NotSent(Unsent),
}

impl From<Fate> for FrameEnd {
    fn from(fate: Fate) -> Self {
        match fate {
            Fate::Answered => Self::Delivered,
            Fate::Unanswered | Fate::CutShort => Self::NotAcknowledged,
            Fate::Unsent => Self::NotSent(Unsent::Over),
        }
    }
}

/// The end of a command, with its ticket.
pub enum StationEnd<T, B> {
    /// The frame came to this, and here is a block for the next.
    Frame(TicketOf<Frames, T>, FrameEnd, B),
    /// The request came to this.
    Asked(TicketOf<Asks, T>, FrameEnd),
    /// It is so.
    Agreed(TicketOf<Windows, T>),
}

/// What of an end lies in a lane beside its ticket.
pub enum EndWord<B> {
    Frame(FrameEnd, B),
    Asked(FrameEnd),
    Agreed,
}

impl<T, B> StationEnd<T, B> {
    /// The end parted, as [`StationCommand::part`].
    pub fn part(self) -> (T, EndWord<B>) {
        match self {
            Self::Frame(ticket, end, block) => (ticket.0, EndWord::Frame(end, block)),
            Self::Asked(ticket, end) => (ticket.0, EndWord::Asked(end)),
            Self::Agreed(ticket) => (ticket.0, EndWord::Agreed),
        }
    }

    /// The same behind the lane, as [`StationCommand::join`].
    pub fn join((ticket, word): (T, EndWord<B>)) -> Self {
        match word {
            EndWord::Frame(end, block) => Self::Frame(TicketOf::new(ticket), end, block),
            EndWord::Asked(end) => Self::Asked(TicketOf::new(ticket), end),
            EndWord::Agreed => Self::Agreed(TicketOf::new(ticket)),
        }
    }
}

/// The commands of a station that were taken and have not ended, a place a kind: their tickets.
/// What a command does lies with what it changes.
pub struct StationLane<T, B> {
    frame: FramePlace<TicketOf<Frames, T>, B>,
    ask: Place<TicketOf<Asks, T>>,
    agreement: Place<TicketOf<Windows, T>>,
}

enum Place<T> {
    Free,
    Taken(T),
}

impl<T> Place<T> {
    /// The ticket, when one lies here.
    fn give(&mut self) -> Option<T> {
        match core::mem::replace(self, Self::Free) {
            Self::Taken(ticket) => Some(ticket),
            Self::Free => None,
        }
    }
}

enum FramePlace<T, B> {
    Free,
    /// The frame lies in the port, or came to an end that waits for a block.
    Taken(T),
    /// It was not laid.
    Refused(T, Unsent, B),
}

impl<T, B> StationLane<T, B> {
    pub(super) const fn new() -> Self {
        Self {
            frame: FramePlace::Free,
            ask: Place::Free,
            agreement: Place::Free,
        }
    }
}

/// The parts of a radio that has a station, as its controller commands it.
pub trait StationCommanded<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>
{
    /// Take `command`.
    fn take(&mut self, command: StationCommand<T, P::Block>, port: &mut P, now: Instant);

    /// The next command that ended.
    fn give(&mut self, port: &mut P) -> Option<StationEnd<T, P::Block>>;
}

/// The station and the places of its commands, among the parts of a radio.
macro_rules! commanded {
    (|$parts:ident| $station:expr, $lane:expr) => {
        fn take(&mut self, command: StationCommand<T, P::Block>, port: &mut P, now: Instant) {
            let $parts = self;
            $lane.take($station, command, port, now);
        }

        fn give(&mut self, port: &mut P) -> Option<StationEnd<T, P::Block>> {
            let $parts = self;
            $lane.give($station, port)
        }
    };
}

impl<
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> StationCommanded<'id, P, T, 1, BYTES, FRAMES>
    for StationParts<'id, P, GROUPS, AGREEMENTS, WINDOW, T>
{
    commanded!(|parts| &mut parts.0, parts.1);
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T,
    const PEERS: usize,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> StationCommanded<'id, P, T, PEERS, BYTES, FRAMES>
    for Both<'id, P, CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS, WINDOW, T>
{
    commanded!(|parts| &mut parts.0, parts.3);
}

impl<T, B: FrameRoom> StationLane<T, B> {
    fn take<
        'id,
        P,
        const GROUPS: usize,
        const AGREEMENTS: usize,
        const WINDOW: usize,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        part: &mut Part<'id, P, Station, 1, GROUPS, AGREEMENTS, WINDOW>,
        command: StationCommand<T, B>,
        port: &mut P,
        now: Instant,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES> + TxTypes<Block = B>,
    {
        match command {
            StationCommand::Frame(ticket, frame) => {
                self.frame = match part.lay_given(port, frame, now) {
                    Ok(()) => FramePlace::Taken(ticket),
                    Err((why, block)) => FramePlace::Refused(ticket, why, block),
                };
            }
            StationCommand::Ask(ticket, ask) => {
                part.ask(ask);
                self.ask = Place::Taken(ticket);
            }
            StationCommand::Agreement(ticket, tid, agreed) => {
                part.agreed(port, tid, agreed);
                self.agreement = Place::Taken(ticket);
            }
        }
    }

    fn give<
        'id,
        P,
        const GROUPS: usize,
        const AGREEMENTS: usize,
        const WINDOW: usize,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        part: &mut Part<'id, P, Station, 1, GROUPS, AGREEMENTS, WINDOW>,
        port: &mut P,
    ) -> Option<StationEnd<T, B>>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES> + TxTypes<Block = B>,
    {
        if let Some(ticket) = self.agreement.give() {
            return Some(StationEnd::Agreed(ticket));
        }
        if let Asked::Ended(fate) = part.asked
            && let Some(ticket) = self.ask.give()
        {
            part.asked = Asked::Nothing;
            return Some(StationEnd::Asked(ticket, fate.into()));
        }
        match core::mem::replace(&mut self.frame, FramePlace::Free) {
            FramePlace::Free => None,
            FramePlace::Refused(ticket, why, block) => {
                Some(StationEnd::Frame(ticket, FrameEnd::NotSent(why), block))
            }
            FramePlace::Taken(ticket) => {
                // Its end is told with a block for the next frame: without one free, behind a
                // later section.
                if let Some((_, _, fate)) = part.given.ended()
                    && let Ok(block) = port.lend_block()
                {
                    part.given.read();
                    return Some(StationEnd::Frame(ticket, fate.into(), block));
                }
                self.frame = FramePlace::Taken(ticket);
                None
            }
        }
    }
}

impl<'id, P, const GROUPS: usize, const AGREEMENTS: usize, const WINDOW: usize>
    Part<'id, P, Station, 1, GROUPS, AGREEMENTS, WINDOW>
where
    P: PortBase<'id>,
{
    /// Lay `frame` at the tail of its list, numbered, and sealed when it is to be.
    ///
    /// # Errors
    ///
    /// Why it does not go, with its block. No number was drawn but the packet number that a key
    /// without one more refused.
    fn lay_given<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        frame: GivenFrame<P::Block>,
        now: Instant,
    ) -> Result<(), (Unsent, P::Block)>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let GivenFrame {
            block,
            length,
            order,
        } = frame;
        let FrameOrder {
            class,
            sealed,
            plan,
            until,
        } = order;
        if self.data != Data::Flowing {
            return Err((Unsent::Stopped, block));
        }
        if until <= now || port.rate(PhyRate::Legacy(plan.rate())).is_none() {
            return Err((Unsent::Over, block));
        }
        let peer = PeerOf::ACCESS_POINT;
        let link = self.plane.link_of(peer);
        let lane = class.lane(link.map(|link| link.header.peer_qos()));
        let key = peer.index().slot(&mut self.keys);
        let place = key.at();
        let (link, sequence, drawn) = match (self.plane.numbered(peer), sealed, lane) {
            (Some((linked, own)), sealed, lane) => {
                let drawn = match sealed {
                    FrameProtection::Unprotected => None,
                    FrameProtection::Protected => {
                        let drawn = key
                            .transmit()
                            .and_then(|key| key.draw(CcmpKeyId::PAIRWISE).ok());
                        if drawn.is_none() {
                            return Err((Unsent::NoKey, block));
                        }
                        drawn
                    }
                };
                let sequence = match lane {
                    Lane::Own(_) => own.take(),
                    Lane::Tid(tid) => linked.numbers.counter(tid, own).take(),
                };
                (linked.serial(), sequence, drawn)
            }
            (None, FrameProtection::Unprotected, Lane::Own(_)) => {
                (LinkSerial::BEFORE_ANY, self.plane.number(), None)
            }
            (None, _, _) => return Err((Unsent::NoLink, block)),
        };
        let mic = if drawn.is_some() { CCMP_MIC_LEN } else { 0 };
        let psdu = length.get().saturating_add(mic).saturating_add(FCS_LEN);
        let id = self.names.next(OwnKind::Given);
        let laying = LayingBlock {
            seal: match drawn {
                Some(_) => Seal::Ccmp128,
                None => Seal::Open,
            },
            record: Frame {
                sequence,
                link,
                key: place,
                number: PacketNumberOf::drawn(drawn),
                psdu: PsduOctets::new(
                    Length::<{ u16::MAX as usize }>::clamped(psdu)
                        .to_u16()
                        .into(),
                ),
                admitted: now,
                what: What::Own(id, 0),
            },
        };
        let Ok(()) = port.lay_block::<Station, core::convert::Infallible>(
            Self::list::<PEERS>(lane),
            block,
            // As the block's own octets, a buffer's at most.
            Length::clamped(length.get()),
            |mpdu| {
                number(mpdu, class.header(), sequence, drawn);
                Ok(laying)
            },
        );
        let manner = Manner {
            plan,
            response: class.response(),
            until: Some(until),
        };
        self.names.laid(id);
        self.given.laid(id, lane, link, manner);
        Ok(())
    }

    /// The controller asks for an agreement: the TID is lent nothing from now on.
    fn ask(&mut self, ask: AgreementAsk) {
        let peer = PeerOf::ACCESS_POINT;
        self.asked = match self.plane.linked_mut(peer) {
            Some(linked) if linked.link.header.peer_qos() == PeerQos::Qos => {
                linked.kept.hold = Hold::Draining(ask.tid);
                Asked::Rests(peer, ask)
            }
            Some(_) | None => Asked::Ended(Fate::Unsent),
        };
    }

    /// The negotiation of `tid` ended as `agreed` says, or its agreement: the TID rests no more.
    fn agreed<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &P,
        tid: WmmUserPriority,
        agreed: Agreed,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let peer = PeerOf::ACCESS_POINT;
        let queue = peer.queue(tid);
        let Some(linked) = self.plane.linked_mut(peer) else {
            return;
        };
        let hold = linked.kept.hold;
        if hold.tid() == Some(tid) {
            linked.kept.hold = Hold::Nothing;
        }
        match (agreed, hold) {
            // The window begins where the request said.
            (Agreed::Window(size), Hold::Named(named, first)) if named == tid => {
                let window = TxWindow::new(first, size);
                self.plane.agreement(queue, Some(window));
                if empty(port, queue.id::<PEERS>()) {
                    self.plane.begins(queue);
                }
            }
            (Agreed::Window(_) | Agreed::Nothing, _) => self.plane.agreement(queue, None),
        }
        // The request has not been written: nobody hears it.
        if matches!(self.asked, Asked::Rests(_, ask) if ask.tid == tid) {
            self.asked = Asked::Ended(Fate::Unsent);
        }
    }
}

/// Write the numbers of the MPDU `mpdu`, whose MAC header is `header` octets: its Sequence Number,
/// and behind the header the CCMP header of what was `drawn` for it.
fn number(mpdu: &mut [u8], header: usize, sequence: SequenceNumber, drawn: Option<Drawn>) {
    if let Some(field) = mpdu
        .get_mut(SEQUENCE_CONTROL..)
        .and_then(|rest| rest.first_chunk_mut::<2>())
    {
        *field = sequence.sequence_control().to_bytes();
    }
    if let Some(drawn) = drawn
        && let Some(field) = mpdu
            .get_mut(header..)
            .and_then(|rest| rest.first_chunk_mut::<CCMP_HEADER_LEN>())
    {
        *field = drawn.ccmp.encode();
    }
}
