//! What a station's controller gives its engine, in the order it gives it, and what each came to.
//!
//! A command goes with the one ticket of its kind ([`StationTickets`]), and its end brings that
//! ticket back: so a controller has one command of a kind on its way and no more, and no place here
//! can be asked to hold two. A command is taken in every state of the data. That is its acceptance: behind it
//! stands one end, also where nothing goes any more.
//!
//! The pump takes the commands from their lane ([`StationCommanded::command`]) and
//! gives the ends up ([`StationCommanded::ended`]) behind each section.
//!
//! What a link is made of is larger than a command: it crosses in a place of the composition's
//! ([`LinkRoom`]), whose handle the command brings and the command's end gives back empty. The
//! place lies in a static, as a hand-over's does.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BackoffSource, FrameRoom, GroupIs, InterfaceProtection, InterfaceRole, KeyStays, KeyWritten,
    LayingBlock, LinkCommands, ManagementTxPlan, NewGroup, PhyRate, ReceivePort, Seal, Station,
    StationHe, StationReceive, SupportedEdca, TxResponse, ValueCommand,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::block_ack::AgreementAsk;
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::ccmp::{
    CCMP_HEADER_LEN, CCMP_MIC_LEN, CcmpKeyId, CcmpPacketNumber, GroupKeyId,
};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_power_save::StaPowerManagement;

use super::keys::{EmptyKeyRoom, KeyIs, KeyRoom, erased};
use super::part::{
    Asked, Data, Has, HasLane, OnAir, Part, Says, SaysHow, StationParts, empty, on_air,
};
use super::{
    Carrying, DataPlace, Engine, EngineOfBoth, EnginePort, GroupKey, Hold, KeyPlace, Network,
    Parts, PeerPlace, Rates, ReceiveRule, Rest, StationLink, Told, Turn, withdraw_own,
};
use crate::events::DataEvent;
use crate::names::PeerOf;
use crate::numbers::Drawn;
use crate::own::{Fate, Lane, Manner, OwnKind};
use crate::plane::{DataLink, FCS_LEN, NewLink, TxWindow};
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
            (Self::Probe | Self::Management, _) => Lane::Own(WmmAccessCategory::Voice),
        }
    }

    const fn response(self) -> TxResponse {
        match self {
            Self::Probe => TxResponse::None,
            Self::Management | Self::Eapol(..) => TxResponse::Ack,
        }
    }

    /// The octets of its MAC header.
    const fn header(self) -> usize {
        match self {
            Self::Eapol(_, PeerQos::Qos) => QOS_HEADER_LEN,
            Self::Eapol(_, PeerQos::NonQos) | Self::Probe | Self::Management => HEADER_LEN,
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

/// What the access point told of a group's key.
pub enum GroupWord {
    /// This key: a frame is received under it above this packet number, the highest that the access
    /// point says it used.
    Key(GroupKeyId, Ccmp128Key, CcmpPacketNumber),
    /// The key of this ID that is installed again, with a higher packet number: no frame at or
    /// below it is received any more.
    Raise(GroupKeyId, CcmpPacketNumber),
}

/// The place in which a [`GroupWord`] crosses, filled: a static of the composition.
pub type GroupRoom = Occupied<'static, GroupWord>;
/// The same, empty: a key in it was erased.
pub type EmptyGroupRoom = &'static mut MaybeUninit<GroupWord>;

/// The keys that go with a frame, or their empty places: neither, one or both.
pub struct Keys<P, G> {
    pub pairwise: Option<P>,
    pub group: Option<G>,
}

/// The keys that a frame brings.
pub type FrameKeys = Keys<KeyRoom, GroupRoom>;
/// Their places, back.
pub type EmptyRooms = Keys<EmptyKeyRoom, EmptyGroupRoom>;

impl<P, G> Keys<P, G> {
    pub const NONE: Self = Self {
        pairwise: None,
        group: None,
    };

    /// The same, and of the pairwise key `one`.
    fn and_pairwise(self, one: P) -> Self {
        Self {
            pairwise: Some(one),
            ..self
        }
    }

    /// The same, and of the group's key `one`.
    fn and_group(self, one: G) -> Self {
        Self {
            group: Some(one),
            ..self
        }
    }
}

/// What follows a frame. The frame's end is told once it is done.
pub enum Then {
    Nothing,
    /// Once it is delivered the link's data goes.
    Release,
    /// Once it is delivered the keys are installed, a pairwise one in the place of the link's.
    Keys(FrameKeys),
    /// However it ends, the link ends behind it. The link's data rests from the taking of the
    /// frame on.
    Unlink,
}

/// A frame of a controller's: an MPDU without its numbers and in the clear, in a block of the port,
/// with what goes before it and what follows it.
pub struct GivenFrame<B> {
    block: B,
    length: Length<{ u16::MAX as usize }>,
    order: FrameOrder,
    before: FrameKeys,
    then: Then,
}

impl<B: FrameRoom> GivenFrame<B> {
    /// The frame that `write` encodes in the front of `block`.
    ///
    /// # Errors
    ///
    /// The block, unused: `write` encoded nothing, or no frame of its class.
    pub fn encode(
        mut block: B,
        order: FrameOrder,
        write: impl FnOnce(&mut [u8]) -> Option<&mut [u8]>,
    ) -> Result<Self, B> {
        let ccmp = match order.sealed {
            FrameProtection::Unprotected => 0,
            FrameProtection::Protected => CCMP_HEADER_LEN,
        };
        let least = order.class.header().saturating_add(ccmp);
        let length = write(block.octets())
            .map(|frame| frame.len())
            .filter(|length| *length >= least);
        match length.and_then(|length| Length::new(length).ok()) {
            Some(length) => Ok(Self {
                block,
                length,
                order,
                before: FrameKeys::NONE,
                then: Then::Nothing,
            }),
            None => Err(block),
        }
    }

    /// The same behind `keys`, which are written first, whatever becomes of the frame.
    #[must_use]
    pub fn behind(self, keys: FrameKeys) -> Self {
        Self {
            before: keys,
            ..self
        }
    }

    /// The same, followed by `then`.
    #[must_use]
    pub fn then(self, then: Then) -> Self {
        Self { then, ..self }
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

    /// Its block, the keys that go before it and what follows it, the frame thrown away.
    pub fn into_parts(self) -> (B, FrameKeys, Then) {
        (self.block, self.before, self.then)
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

/// What the engine is told of the station's link, in the place in which it crosses.
pub enum LinkFacts<K> {
    /// The link to the access point, which the station associated with.
    Made(DataLink<K>),
    /// The access point announced another EDCA set: what goes from now on contends by it.
    Contends(SupportedEdca<K>),
}

/// The place of a station's [`LinkFacts`], filled.
pub type LinkRoom<K> = Occupied<'static, LinkFacts<K>>;
/// The same, empty.
pub type EmptyLinkRoom<K> = &'static mut MaybeUninit<LinkFacts<K>>;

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

/// Where a station is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StationIs {
    Away,
    Home,
}

/// Whether a command that asks the interface for something found its data flowing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Done {
    Done,
    /// The data does not flow, and nothing changed: the radio's stop took what it was asked for.
    Stopped,
}

/// The kinds of a station's commands, each with its ticket, what it brings and what its end does.
macro_rules! station_commands {
    ($(
        $(#[$command:meta])*
        $kind:ident $field:ident ($($word:ident: $Word:ty),*)
            -> $(#[$ended:meta])* $end:ident ($($back:ident: $Back:ty),*);
    )*) => {
        /// The names of the kinds: a ticket is of one ([`TicketOf`]).
        pub mod kind {
            $(#[doc = concat!("Of [`StationCommand::", stringify!($kind), "`](super::StationCommand).")]
            pub enum $kind {})*
        }

        /// The kinds of a station's commands: a ticket each, so its lane has as many cells.
        pub const STATION_COMMANDS: usize = [$(stringify!($kind)),*].len();

        /// The tickets of a station's lane, a kind each.
        pub struct StationTickets<T> {
            $(pub $field: TicketOf<kind::$kind, T>,)*
        }

        impl<T> StationTickets<T> {
            /// Name every ticket of a lane.
            pub fn of([$($field),*]: [T; STATION_COMMANDS]) -> Self {
                Self { $($field: TicketOf::new($field),)* }
            }

            /// All of them again, for the lane's reunion.
            pub fn into_lane(self) -> [T; STATION_COMMANDS] {
                [$(self.$field.0),*]
            }
        }

        /// A command of a station's controller, with its ticket.
        pub enum StationCommand<T, B, K: 'static> {
            $($(#[$command])* $kind(TicketOf<kind::$kind, T>, $($Word),*),)*
        }

        /// What of a command lies in a lane beside its ticket.
        pub enum StationWord<B, K: 'static> {
            $($kind($($Word),*),)*
        }

        impl<T, B, K> StationCommand<T, B, K> {
            /// The command parted, as it goes through a lane.
            pub fn part(self) -> (T, StationWord<B, K>) {
                match self {
                    $(Self::$kind(ticket, $($word),*) => {
                        (ticket.0, StationWord::$kind($($word),*))
                    })*
                }
            }

            /// The same behind the lane, which gives a ticket and a word out as they went in: the
            /// word says of which kind the ticket is. It is the lane's alone to join what it
            /// parted.
            pub fn join((ticket, word): (T, StationWord<B, K>)) -> Self {
                match word {
                    $(StationWord::$kind($($word),*) => {
                        Self::$kind(TicketOf::new(ticket), $($word),*)
                    })*
                }
            }
        }

        /// The end of a command, with its ticket.
        pub enum StationEnd<T, B, K: 'static> {
            $($(#[$ended])* $end(TicketOf<kind::$kind, T>, $($Back),*),)*
        }

        /// What of an end lies in a lane beside its ticket.
        pub enum EndWord<B, K: 'static> {
            $($end($($Back),*),)*
        }

        impl<T, B, K> StationEnd<T, B, K> {
            /// The end parted, as [`StationCommand::part`].
            pub fn part(self) -> (T, EndWord<B, K>) {
                match self {
                    $(Self::$end(ticket, $($back),*) => (ticket.0, EndWord::$end($($back),*)),)*
                }
            }

            /// The same behind the lane, as [`StationCommand::join`].
            pub fn join((ticket, word): (T, EndWord<B, K>)) -> Self {
                match word {
                    $(EndWord::$end($($back),*) => {
                        Self::$end(TicketOf::new(ticket), $($back),*)
                    })*
                }
            }
        }
    };
}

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

station_commands! {
    /// Send this frame.
    Frame frame (given: GivenFrame<B>) ->
        /// The frame came to this and what follows it is done. Here are a block for the next and
        /// the places of its keys.
        Frame (end: FrameEnd, block: B, rooms: EmptyRooms);
    /// Ask the access point for an agreement. The TID is sent nothing until its
    /// [`Self::Agreement`].
    Ask ask (asked: AgreementAsk) ->
        /// The request came to this.
        Asked (end: FrameEnd);
    /// The negotiation of the TID ended so, or its agreement: its data goes on. It is said at every
    /// end of a negotiation, refused, unanswered and not delivered too.
    Agreement agreement (tid: WmmUserPriority, agreed: Agreed) ->
        /// It is so.
        Agreed ();
    /// The link is so. One that is made rests until its [`Self::Release`], and its place carries no
    /// link before: a controller that links again waited for the end of [`Self::Unlink`].
    Link link (room: LinkRoom<K>) ->
        /// The link is as it was told, and here is its place for the next word.
        Linked (done: Done, room: EmptyLinkRoom<K>);
    /// The link ends, and its keys with it.
    Unlink unlink () ->
        /// The link ended, and none of its keys is installed.
        Unlinked ();
    /// The link's data goes.
    Release release () -> Released (done: Done);
    /// The interface receives this.
    Receive receive (rule: StationReceive<K>, protection: InterfaceProtection)
        -> Receives (done: Done);
    /// The interface's HE state.
    He he (state: StationHe) -> He (done: Done);
    /// The station leaves the access point's channel, or came back: the engine tells the access
    /// point so. From the word that it leaves on its link's data rests, and goes again from the
    /// word that it is back, whatever becomes of that word.
    Is is (at: StationIs, how: SaysHow) ->
        /// The access point was told so far where the station is.
        Is (end: FrameEnd);
    /// The interface stops, whatever else goes on with the radio: a frame that was given before
    /// goes or ends by its time, then the receive rule goes off, the link ends with its keys, and
    /// what the engine owed of its own is withdrawn. It is the last of a run's commands.
    Stop stop () ->
        /// The interface is empty: it has no rule, no link and no key, and nothing of it lies in the
        /// port or is on the air. It is told behind the end of every other command.
        Stopped ();
}

/// The commands of a station that were taken and have not ended, a place a kind: their tickets.
/// What a command does lies with what it changes.
pub struct StationLane<T, B, K: 'static> {
    frame: FramePlace<TicketOf<kind::Frame, T>, B>,
    ask: Place<TicketOf<kind::Ask, T>>,
    agreement: Place<TicketOf<kind::Agreement, T>>,
    link: Place<(TicketOf<kind::Link, T>, Done, EmptyLinkRoom<K>)>,
    unlink: Place<TicketOf<kind::Unlink, T>>,
    release: Place<(TicketOf<kind::Release, T>, Done)>,
    receive: Place<(TicketOf<kind::Receive, T>, Done)>,
    he: Place<(TicketOf<kind::He, T>, Done)>,
    is: Place<TicketOf<kind::Is, T>>,
    stop: StopPlace<TicketOf<kind::Stop, T>>,
    /// The places of the frame's keys that are empty again.
    rooms: EmptyRooms,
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

/// The stop of the interface.
enum StopPlace<T> {
    Free,
    /// It waits for the frame that was given before.
    Waits(T),
    /// What the interface had goes.
    Goes(T),
}

/// The frame that a controller gave, from its taking to the telling of its end.
enum FramePlace<T, B> {
    Free,
    /// The pairwise key that goes before it is being written.
    Behind(T, GivenFrame<B>),
    /// It lies in the port, and this follows it.
    Lies(T, Then),
    /// It came to this, and what follows it is being done.
    Follows(T, FrameEnd, Following),
    /// All of it is done, and its end waits for a block.
    Ended(T, FrameEnd),
    /// It was not laid, and this is done behind it all the same.
    Refused(T, Unsent, B, Behind),
}

/// What is done behind a frame that was not laid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Behind {
    Nothing,
    /// The link ends.
    Unlink,
}

/// What is being done behind a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Following {
    /// The pairwise key is written.
    Key,
    /// The link ends.
    Unlink,
}

impl<T, B, K> StationLane<T, B, K> {
    /// Whether a frame, or what follows it, is under way.
    const fn sends(&self) -> bool {
        matches!(
            self.frame,
            FramePlace::Behind(..) | FramePlace::Lies(..) | FramePlace::Follows(..)
        )
    }

    /// Whether every command but a stop has ended.
    const fn stops_alone(&self) -> bool {
        const fn free<P>(place: &Place<P>) -> bool {
            matches!(place, Place::Free)
        }
        matches!(self.frame, FramePlace::Free)
            && free(&self.ask)
            && free(&self.agreement)
            && free(&self.link)
            && free(&self.unlink)
            && free(&self.release)
            && free(&self.receive)
            && free(&self.he)
            && free(&self.is)
    }

    /// The place of a pairwise key is empty again. It is of a frame that is here; `Some`: of none.
    pub(super) fn keep(&mut self, room: EmptyKeyRoom) -> Option<EmptyKeyRoom> {
        if let FramePlace::Free = self.frame {
            return Some(room);
        }
        self.home(|rooms| rooms.and_pairwise(room));
        None
    }

    /// Another of the frame's places is empty again.
    fn home(&mut self, with: impl FnOnce(EmptyRooms) -> EmptyRooms) {
        self.rooms = with(core::mem::replace(&mut self.rooms, EmptyRooms::NONE));
    }

    /// The keys that would have followed a frame do not come: they are erased, and their places are
    /// empty.
    fn rooms_of(&mut self, then: Then) {
        let Then::Keys(keys) = then else {
            return;
        };
        if let Some(room) = keys.pairwise {
            self.home(|rooms| rooms.and_pairwise(erased(room)));
        }
        if let Some(room) = keys.group {
            self.home(|rooms| rooms.and_group(erased_word(room)));
        }
    }
}

/// Erase the key that lies in `room`: the place is empty.
fn erased_word(mut room: GroupRoom) -> EmptyGroupRoom {
    if let GroupWord::Key(_, key, _) = &mut *room {
        key.erase();
    }
    let (_, empty) = room.vacate();
    empty
}

impl<T, B, K: 'static> StationLane<T, B, K> {
    pub(super) const fn new() -> Self {
        Self {
            frame: FramePlace::Free,
            ask: Place::Free,
            agreement: Place::Free,
            link: Place::Free,
            unlink: Place::Free,
            release: Place::Free,
            receive: Place::Free,
            he: Place::Free,
            is: Place::Free,
            stop: StopPlace::Free,
            rooms: EmptyRooms::NONE,
        }
    }
}

/// The engine of a radio that has a station, as its controller commands it.
pub trait StationCommanded<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T,
    const PEERS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
>
{
    /// Take `command`, and let go what it lets go.
    fn command<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        command: StationCommand<T, P::Block, P::Caps>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest;

    /// Do what follows a frame that ended, and what a frame waits for that a key goes before. A
    /// pump asks behind each section, before [`Self::ended`]: what is left to do.
    fn follows<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest;

    /// The next command that ended, with its ticket. A pump asks behind each section, until there
    /// is none.
    fn ended(&mut self, port: &mut P) -> Option<StationEnd<T, P::Block, P::Caps>>;
}

/// The commands of a station, taken and given by its engine, whichever other interface it has.
macro_rules! commanded {
    () => {
        fn command<
            N: Network<P::Room, P::Lent, PEERS, MSDU>,
            R: Rates<'id, P::Caps>,
            E: EventSink<DataEvent>,
            C: Told<'id>,
            D: BackoffSource,
        >(
            &mut self,
            command: StationCommand<T, P::Block, P::Caps>,
            turn: &mut Turn<'_, P, N, R, E, C, D>,
        ) -> Rest {
            take(self, command, turn)
        }

        fn follows<
            N: Network<P::Room, P::Lent, PEERS, MSDU>,
            R: Rates<'id, P::Caps>,
            E: EventSink<DataEvent>,
            C: Told<'id>,
            D: BackoffSource,
        >(
            &mut self,
            turn: &mut Turn<'_, P, N, R, E, C, D>,
        ) -> Rest {
            follow(self, turn)
        }

        fn ended(&mut self, port: &mut P) -> Option<StationEnd<T, P::Block, P::Caps>> {
            give(self, port)
        }
    };
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> StationCommanded<'id, P, T, PEERS, MSDU, BYTES, FRAMES>
    for Engine<
        'r,
        'id,
        P,
        StationParts<'r, 'id, P, GROUPS, AGREEMENTS, STAGING, WINDOW, T>,
        PEERS,
        LENT,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
    >
where
    StationParts<'r, 'id, P, GROUPS, AGREEMENTS, STAGING, WINDOW, T>:
        Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    commanded!();
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T,
    const PEERS: usize,
    const CLIENTS: usize,
    const LENT: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> StationCommanded<'id, P, T, PEERS, MSDU, BYTES, FRAMES>
    for EngineOfBoth<
        'r,
        'id,
        P,
        PEERS,
        CLIENTS,
        LENT,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
        WINDOW,
        T,
    >
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    commanded!();
}

/// The station, among the parts of a radio.
fn part<
    's,
    'r,
    'id: 'r,
    P: ReceivePort<'id>,
    S,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
>(
    parts: &'s mut S,
) -> &'s mut Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>
where
    S: Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
{
    parts.part_mut()
}

/// Take `command`: it changes what it is about, and its ticket lies in
/// its place until it ended.
fn take<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    T,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    command: StationCommand<T, P::Block, P::Caps>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    match command {
        StationCommand::Frame(ticket, mut frame) => {
            if let Then::Unlink = frame.then
                && let Some(linked) = part(&mut engine.parts)
                    .plane
                    .linked_mut(PeerOf::ACCESS_POINT)
            {
                linked.kept.carriage.hold(turn.now);
            }
            let keys = core::mem::replace(&mut frame.before, FrameKeys::NONE);
            engine.parts.lane().frame = FramePlace::Behind(ticket, frame);
            let rest = installs(engine, keys, turn);
            return rest.and(follow(engine, turn));
        }
        StationCommand::Is(ticket, is, how) => {
            engine.parts.lane().is = Place::Taken(ticket);
            let station = part(&mut engine.parts);
            let flows = station.data == Data::Flowing;
            match station.plane.linked_mut(PeerOf::ACCESS_POINT) {
                Some(linked) if flows => {
                    let says = match is {
                        StationIs::Away => {
                            linked.kept.carriage.hold(turn.now);
                            StaPowerManagement::PowerSave
                        }
                        StationIs::Home => {
                            linked.carries(turn.now);
                            StaPowerManagement::Active
                        }
                    };
                    station.says = Says::Yet(says, how);
                }
                Some(_) | None => station.says = Says::Ended(Fate::Unsent),
            }
        }
        StationCommand::Ask(ticket, ask) => {
            part(&mut engine.parts).ask(ask);
            engine.parts.lane().ask = Place::Taken(ticket);
        }
        StationCommand::Agreement(ticket, tid, agreed) => {
            part(&mut engine.parts).agreed(turn.port, tid, agreed);
            engine.parts.lane().agreement = Place::Taken(ticket);
        }
        StationCommand::Link(ticket, room) => {
            let (done, rest) = told(engine, &room, turn);
            let (_, room) = room.vacate();
            engine.parts.lane().link = Place::Taken((ticket, done, room));
            return rest;
        }
        StationCommand::Unlink(ticket) => {
            engine.parts.lane().unlink = Place::Taken(ticket);
            return unlink(engine, turn);
        }
        StationCommand::Release(ticket) => {
            let (done, rest) = release(engine, turn);
            engine.parts.lane().release = Place::Taken((ticket, done));
            return rest;
        }
        StationCommand::Receive(ticket, rule, protection) => {
            let done = receives(engine, &rule, protection, turn.port);
            engine.parts.lane().receive = Place::Taken((ticket, done));
        }
        StationCommand::He(ticket, he) => {
            let done = match part(&mut engine.parts).data {
                Data::Flowing => {
                    turn.port.set_values(ValueCommand::SetHe(he));
                    Done::Done
                }
                Data::Stopped | Data::Rested => Done::Stopped,
            };
            engine.parts.lane().he = Place::Taken((ticket, done));
        }
        StationCommand::Stop(ticket) => {
            engine.parts.lane().stop = StopPlace::Waits(ticket);
            return follow(engine, turn);
        }
    }
    engine.intake(turn)
}

/// The link is as `facts` say: whether there was data to tell it, and what is left to do.
fn told<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    facts: &LinkFacts<P::Caps>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> (Done, Rest)
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let DataPlace::Flowing(mut data) = engine.data() else {
        return (Done::Stopped, Rest::Event);
    };
    match (facts, data.access_point()) {
        (LinkFacts::Made(link), PeerPlace::Free(free)) => {
            // A link's numbers begin with it: its receiver knows none of them before.
            let link = StationLink {
                bss: link.bss,
                link: NewLink {
                    data: link.peer,
                    first: SequenceNumber::ZERO,
                },
            };
            (Done::Done, free.link(link, Carrying::Held, turn))
        }
        // The controller waited for the end of its last link.
        (LinkFacts::Made(_), PeerPlace::Linked(_)) => (Done::Stopped, Rest::Event),
        (LinkFacts::Contends(edca), _) => {
            part(&mut engine.parts).plane.edca(*edca);
            (Done::Done, Rest::Event)
        }
    }
}

/// The interface receives by `rule`, when its data flows.
fn receives<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    rule: &StationReceive<P::Caps>,
    protection: InterfaceProtection,
    port: &mut P,
) -> Done
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let DataPlace::Flowing(mut data) = engine.data() else {
        return Done::Stopped;
    };
    match data.rule() {
        ReceiveRule::Off(off) => off.set(rule, protection, port),
        ReceiveRule::Set(mut set) => set.change(rule, protection, port),
    }
    Done::Done
}

/// Install `keys`, those of the frame that is in its place: the pairwise one once nothing of the
/// link's is on the air, in the place of the link's when it has one, and the group's at once. Where
/// there is no link they are erased.
fn installs<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    T,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    keys: FrameKeys,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let mut rest = Rest::Event;
    if let Some(room) = keys.group {
        let station = part(&mut engine.parts);
        let linked = station.plane.linked(PeerOf::ACCESS_POINT).is_some();
        if station.data == Data::Flowing && linked {
            station.group_word(&room, turn.port);
            // What the ring holds of a key that left is refused as it is read.
            rest = Rest::Round;
        }
        let room = erased_word(room);
        engine.parts.lane().home(|rooms| rooms.and_group(room));
    }
    let Some(room) = keys.pairwise else {
        return rest;
    };
    // The controller waits for the end of each frame that brings a key, so none is being written.
    let station = part(&mut engine.parts);
    if station.data == Data::Flowing
        && !station.writes()
        && let DataPlace::Flowing(mut data) = engine.data()
        && let PeerPlace::Linked(peer) = data.access_point()
    {
        let written = match peer.into_key() {
            KeyPlace::Empty(place) => place.install(room, turn),
            KeyPlace::Installed(place) => place.renew(room, turn),
            // Asked above, and nothing was written since.
            KeyPlace::Writing(_) => Rest::Event,
        };
        return rest.and(written);
    }
    let room = erased(room);
    engine.parts.lane().home(|rooms| rooms.and_pairwise(room));
    rest
}

/// Do what the frame in its place waits for, and what follows it, as far as it goes now.
fn follow<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    T,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let rest = follow_frame(engine, turn);
    let lane = engine.parts.lane();
    let ticket = match core::mem::replace(&mut lane.stop, StopPlace::Free) {
        StopPlace::Waits(ticket) if !lane.sends() => ticket,
        stop => {
            lane.stop = stop;
            return rest;
        }
    };
    lane.stop = StopPlace::Goes(ticket);
    if let DataPlace::Flowing(mut data) = engine.data()
        && let ReceiveRule::Set(set) = data.rule()
    {
        set.end(turn.port);
    }
    let rest = rest.and(unlink(engine, turn));
    withdraw_own::<Station, _, PEERS, _, _>(turn.port);
    part(&mut engine.parts).own_withdrawn();
    rest.and(engine.intake(turn))
}

/// Do what is next for the frame that was given.
fn follow_frame<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    T,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let mut rest = Rest::Event;
    // A frame has three steps at most: laid, ended, followed.
    loop {
        let station = part(&mut engine.parts);
        let sent = station.given.ended().map(|(_, _, fate)| fate);
        let writes = station.writes();
        let unlinked = station.unlinked();
        let lane = engine.parts.lane();
        match core::mem::replace(&mut lane.frame, FramePlace::Free) {
            FramePlace::Behind(ticket, frame) if !writes => {
                let laid = part(&mut engine.parts).lay_given(turn.port, frame, turn.now);
                let lane = engine.parts.lane();
                lane.frame = match laid {
                    Ok(then) => FramePlace::Lies(ticket, then),
                    Err((why, block, Then::Unlink)) => {
                        lane.frame = FramePlace::Refused(ticket, why, block, Behind::Unlink);
                        return rest.and(unlink(engine, turn));
                    }
                    Err((why, block, then)) => {
                        lane.rooms_of(then);
                        FramePlace::Refused(ticket, why, block, Behind::Nothing)
                    }
                };
                rest = rest.and(engine.intake(turn));
                return rest;
            }
            FramePlace::Lies(ticket, then) if let Some(fate) = sent => {
                let end = FrameEnd::from(fate);
                match (then, end) {
                    (Then::Keys(keys), FrameEnd::Delivered) => {
                        lane.frame = FramePlace::Follows(ticket, end, Following::Key);
                        rest = rest.and(installs(engine, keys, turn));
                    }
                    (Then::Unlink, _) => {
                        lane.frame = FramePlace::Follows(ticket, end, Following::Unlink);
                        rest = rest.and(unlink(engine, turn));
                    }
                    (Then::Release, FrameEnd::Delivered) => {
                        lane.frame = FramePlace::Ended(ticket, end);
                        rest = rest.and(release(engine, turn).1);
                    }
                    (then, _) => {
                        lane.rooms_of(then);
                        lane.frame = FramePlace::Ended(ticket, end);
                    }
                }
            }
            FramePlace::Follows(ticket, end, following)
                if match following {
                    Following::Key => !writes,
                    Following::Unlink => unlinked,
                } =>
            {
                lane.frame = FramePlace::Ended(ticket, end);
            }
            frame => {
                lane.frame = frame;
                return rest;
            }
        }
    }
}

/// End the station's link, when it has one.
fn unlink<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    if let DataPlace::Flowing(mut data) = engine.data()
        && let PeerPlace::Linked(peer) = data.access_point()
    {
        return peer.unlink(turn);
    }
    Rest::Event
}

/// Let the data of the station's link go: whether there was a link.
fn release<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    D: BackoffSource,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> (Done, Rest)
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    if let DataPlace::Flowing(mut data) = engine.data()
        && let PeerPlace::Linked(mut peer) = data.access_point()
    {
        return (Done::Done, peer.release(turn));
    }
    (Done::Stopped, Rest::Event)
}

/// The next command that ended.
fn give<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    T,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
    port: &mut P,
) -> Option<StationEnd<T, P::Block, P::Caps>>
where
    S: Has<Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
{
    let station = part(&mut engine.parts);
    let asked = match station.asked {
        Asked::Ended(fate) => Some(fate),
        Asked::Nothing | Asked::Rests(..) | Asked::Written(..) => None,
    };
    let said = match station.says {
        Says::Ended(fate) => Some(fate),
        Says::Nothing | Says::Yet(..) | Says::Written => None,
    };
    let unlinked = station.unlinked();
    let lane = engine.parts.lane();
    if let Some((ticket, done, room)) = lane.link.give() {
        return Some(StationEnd::Linked(ticket, done, room));
    }
    if let Some((ticket, done)) = lane.release.give() {
        return Some(StationEnd::Released(ticket, done));
    }
    if let Some((ticket, done)) = lane.receive.give() {
        return Some(StationEnd::Receives(ticket, done));
    }
    if let Some((ticket, done)) = lane.he.give() {
        return Some(StationEnd::He(ticket, done));
    }
    if let Some(ticket) = lane.agreement.give() {
        return Some(StationEnd::Agreed(ticket));
    }
    if unlinked && let Some(ticket) = lane.unlink.give() {
        return Some(StationEnd::Unlinked(ticket));
    }
    if let Some(fate) = asked
        && let Some(ticket) = lane.ask.give()
    {
        part(&mut engine.parts).asked = Asked::Nothing;
        return Some(StationEnd::Asked(ticket, fate.into()));
    }
    if let Some(fate) = said
        && let Some(ticket) = lane.is.give()
    {
        part(&mut engine.parts).says = Says::Nothing;
        return Some(StationEnd::Is(ticket, fate.into()));
    }
    match core::mem::replace(&mut lane.frame, FramePlace::Free) {
        FramePlace::Free => None,
        FramePlace::Refused(ticket, why, block, behind)
            if behind == Behind::Nothing || unlinked =>
        {
            let rooms = core::mem::replace(&mut lane.rooms, EmptyRooms::NONE);
            Some(StationEnd::Frame(
                ticket,
                FrameEnd::NotSent(why),
                block,
                rooms,
            ))
        }
        FramePlace::Ended(ticket, end) => {
            // Its end is told with a block for the next frame: without one free, behind a later
            // section.
            let Ok(block) = port.lend_block() else {
                lane.frame = FramePlace::Ended(ticket, end);
                return None;
            };
            let rooms = core::mem::replace(&mut lane.rooms, EmptyRooms::NONE);
            part(&mut engine.parts).given.read();
            Some(StationEnd::Frame(ticket, end, block, rooms))
        }
        yet => {
            lane.frame = yet;
            None
        }
    }
    .or_else(|| {
        // The last of the ends: nothing else is under way.
        let peer = PeerOf::<Station, 1>::ACCESS_POINT.peer();
        let air = on_air(port, Station::ROLE, peer);
        let lane = engine.parts.lane();
        let ticket = match core::mem::replace(&mut lane.stop, StopPlace::Free) {
            StopPlace::Goes(ticket) if unlinked && lane.stops_alone() && air == OnAir::Nothing => {
                ticket
            }
            stop => {
                lane.stop = stop;
                return None;
            }
        };
        Some(StationEnd::Stopped(ticket))
    })
}

impl<
    'r,
    'id: 'r,
    P,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Part<'r, 'id, P, Station, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>
where
    P: ReceivePort<'id>,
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
    ) -> Result<Then, (Unsent, P::Block, Then)>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let GivenFrame {
            block,
            length,
            order,
            before: _,
            then,
        } = frame;
        let FrameOrder {
            class,
            sealed,
            plan,
            until,
        } = order;
        if self.data != Data::Flowing {
            return Err((Unsent::Stopped, block, then));
        }
        if until <= now || port.rate(PhyRate::Legacy(plan.rate())).is_none() {
            return Err((Unsent::Over, block, then));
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
                            return Err((Unsent::NoKey, block, then));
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
            (None, _, _) => return Err((Unsent::NoLink, block, then)),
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
        Ok(then)
    }

    /// Whether the station has no link, and none of a link's keys is installed or being written.
    fn unlinked(&self) -> bool {
        let peer = PeerOf::ACCESS_POINT;
        self.plane.linked(peer).is_none() && peer.index().entry(&self.keys).is() == KeyIs::Empty
    }

    /// Whether a pairwise key is being written, or removed.
    fn writes(&self) -> bool {
        PeerOf::ACCESS_POINT.index().entry(&self.keys).is() == KeyIs::Writing
    }

    /// The access point's `word` of its group's key, at once. A new key takes the place of the one
    /// of its ID, or of the oldest where there is no empty one: the others stay until a frame comes
    /// under a newer one (IEEE Std 802.11-2024, 12.6.19).
    pub(super) fn group_word<C: LinkCommands<'id>>(&mut self, word: &GroupWord, port: &mut C) {
        let (key_id, key, received) = match word {
            GroupWord::Raise(key_id, received) => {
                let keys = self.groups.iter_mut().filter_map(|group| group.live_mut());
                for key in keys.filter(|key| key.key_id == *key_id) {
                    key.receive.raise(*received);
                }
                return;
            }
            GroupWord::Key(key_id, key, received) => (*key_id, key, *received),
        };
        let full = self.groups.iter().all(|group| group.live().is_some());
        let oldest = self
            .groups
            .iter()
            .filter_map(|group| group.live())
            .map(|key| key.newer)
            .max()
            .filter(|_| full);
        let of_its_id = |key: &GroupKey| key.key_id == key_id;
        let any = self
            .groups
            .iter()
            .filter_map(|group| group.live())
            .any(of_its_id);
        for group in &mut self.groups {
            let leaves = |live: &mut GroupKey| {
                if of_its_id(live) || (!any && Some(live.newer) == oldest) {
                    KeyStays::Leaves
                } else {
                    live.newer = live.newer.saturating_add(1);
                    KeyStays::Stays
                }
            };
            let _: Option<KeyWritten> = group.remove(port, leaves);
        }
        let new = || {
            Some(NewGroup {
                key_id,
                key,
                live: || GroupKey {
                    key_id,
                    receive: CcmpRxReplayState::new(received),
                    newer: 0,
                },
            })
        };
        if let Some(empty) = self
            .groups
            .iter_mut()
            .find(|group| group.is() == GroupIs::Empty)
        {
            let _: Option<KeyWritten> = empty.write(port, new, |_| KeyStays::Stays);
        }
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
