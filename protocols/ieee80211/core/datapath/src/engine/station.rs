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
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee80211_contracts_lower_mac::{
    FrameRoom, GroupIs, InterfaceProtection, InterfaceRole, KeyStays, KeyWritten, LinkCommands,
    ManagementTxPlan, NewGroup, ReceivePort, Single, Station, StationHe, StationReceive,
    ValueCommand,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{Agreed, AgreementAsk};
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState;
use oer_protocols_ieee80211_wire::ccmp::{CCMP_HEADER_LEN, CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::data::PeerQos;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::network_power::NetworkPower;
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmUserPriority};
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_power_save::StaPowerManagement;

use super::access_point::AccessPointTickets;
use super::idles::{Idles, LastAir};
use super::keys::{EmptyKeyRoom, KeyRoom, erased};
use super::part::{Data, Has, HasLane, OnAir, Part, Says, SaysHow, StationParts, on_air};
use super::radio::FrameGoes;
use super::{
    Carrying, Engine, EngineOfBoth, EnginePort, GroupKey, KeyPlace, Parts, PeerPlace, Query,
    Question, ReceiveRule, Rest, Silence, StationLink, Surrounds, Turn, more_than, withdraw_own,
};
use crate::names::PeerOf;
use crate::own::{Fate, GIVEN_FRAMES, GivenLines, Lane, PeerAt};
use crate::plane::{BssData, DataLink, NewLink};
use crate::queues::{MANAGEMENT, OwnList};
use crate::quiet::QuietInterval;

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
    /// Where the frame lies in the port, for the peer and its kind that `link` says; `None` when it
    /// needs a link and has none, or another than it was written for: a peer with QoS is sent QoS Data
    /// alone (IEEE Std 802.11-2024, 10.2.3.2). EAPOL is of a link, and lies among the data that goes
    /// in one row of packet numbers with it: their receiver has one counter for it (12.5.2.4.4). For
    /// a peer with QoS that is a TID's, and for one without it all of its data, which lies in one
    /// list.
    pub(super) const fn lane(self, link: Option<(PeerAt, PeerQos)>) -> Option<Lane> {
        Some(match (self, link) {
            (Self::Eapol(priority, PeerQos::Qos), Some((peer, PeerQos::Qos))) => {
                Lane::Tid(peer, priority)
            }
            (Self::Eapol(_, PeerQos::NonQos), Some((peer, PeerQos::NonQos))) => {
                Lane::Tid(peer, WmmUserPriority::UP0)
            }
            (Self::Eapol(..), Some(_) | None) => return None,
            (Self::Probe | Self::Management, _) => Lane::Own(OwnList::Home(MANAGEMENT)),
        })
    }

    /// `plan` by what answers the frame.
    pub(super) const fn answered(
        self,
        plan: ManagementTxPlan,
    ) -> Single<ManagementTxPlan, ManagementTxPlan> {
        match self {
            Self::Probe => Single::Unanswered(plan),
            Self::Management | Self::Eapol(..) => Single::Acked(plan),
        }
    }

    /// The octets of its MAC header.
    pub(super) const fn header(self) -> usize {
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
pub(super) const SEQUENCE_CONTROL: usize = 22;

/// The line of the one frame that a station's controller has.
const LINE: Index<GIVEN_FRAMES> = Index::FIRST;

/// How a controller wants its frame to go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameOrder {
    pub class: FrameClass,
    /// Under the pairwise key: the MPDU has room for the CCMP header behind its MAC header.
    pub sealed: FrameProtection,
    pub plan: ManagementTxPlan,
    /// From this moment on it does not go.
    pub until: Instant,
    /// On which channel: behind the stay that it is for it does not go either.
    pub goes: FrameGoes,
}

impl FrameOrder {
    /// The same of a frame that is kept for a client that may sleep as long as `sleeps`.
    #[must_use]
    pub const fn kept(self, sleeps: Duration) -> Self {
        Self {
            until: self.until.saturating_add(sleeps),
            ..self
        }
    }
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
    pub(super) fn and_pairwise(self, one: P) -> Self {
        Self {
            pairwise: Some(one),
            ..self
        }
    }

    /// The same, and of the group's key `one`.
    pub(super) fn and_group(self, one: G) -> Self {
        Self {
            group: Some(one),
            ..self
        }
    }
}

/// What follows a frame. The frame's end is told once it is done.
pub enum Then {
    Nothing,
    /// Once it is delivered the link's data goes: once it is acknowledged, or, on a link with a key, as
    /// the access point sends under the key. Its end is [`FrameEnd::Delivered`] then, whatever the air
    /// said of it.
    Release,
    /// Once it is delivered the keys are installed, a pairwise one in the place of the link's.
    Keys(FrameKeys),
    /// However it ends, the link ends behind it. The link's data rests from the taking of the
    /// frame on, or, of a frame that waits for a client that sleeps, from its going on.
    Unlink,
    /// Another farewell. The link's data rests as with [`Self::Unlink`].
    Farewell,
}

impl Then {
    /// Whether the link's data rests from the taking of the frame on.
    pub(super) const fn rests(&self) -> bool {
        matches!(self, Self::Unlink | Self::Farewell)
    }

    /// Whether another frame follows it at once.
    pub(super) const fn is_followed(&self) -> bool {
        matches!(self, Self::Farewell)
    }
}

/// A frame of a controller's: an MPDU without its numbers and in the clear, in a block of the port,
/// with what goes before it and what follows it.
pub struct GivenFrame<B> {
    pub(super) block: B,
    pub(super) length: Length<{ u16::MAX as usize }>,
    pub(super) order: FrameOrder,
    pub(super) before: FrameKeys,
    pub(super) then: Then,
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
            .filter(|length| *length >= least.min(16));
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

/// When the data of a held link goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LetGo {
    /// At once, whatever held it.
    Now,
    /// As far as a [`StationCommand::Rest`] held it. A silence that the port's move for good began goes on.
    FromRest,
    /// As the access point's first frame under the key shows that it has the Message 4 which went with
    /// [`Then::Release`], or as anything else opens the link.
    AsShown,
}

/// What a peer whose TIDs are watched has to say.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Watched {
    /// Data of these was laid and they have no agreement; a request would go now.
    Wants(Priorities),
    /// No BlockAck came of the agreements of these for as long as each may be idle. They stand until
    /// their [`StationCommand::Agreement`].
    Idle(Priorities),
    /// The link ended, there was none, or the data does not flow.
    Over,
}

/// What the engine is told of the station's link, in the place in which it crosses.
pub enum LinkFacts<K> {
    /// The link to the access point, which the station associated with.
    Made(DataLink<K>),
    /// The access point announced other rules of the air: what goes from now on goes by them.
    Follows(BssData<K>),
}

/// The place of a station's [`LinkFacts`], filled.
pub type LinkRoom<K> = Occupied<'static, LinkFacts<K>>;
/// The same, empty.
pub type EmptyLinkRoom<K> = &'static mut MaybeUninit<LinkFacts<K>>;

/// Why a frame was not sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unsent {
    /// The data does not flow.
    Stopped,
    /// Its link ended, or it needs one and there was none.
    NoLink,
    /// It is to be sealed and there is no key, or no packet number left.
    NoKey,
    /// Its time, or the stay on the channel that it was for, was over before the air took it.
    Over,
}

/// What a frame came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameEnd {
    /// Its receiver acknowledged it, or it asks nobody to, or what came of its receiver says that it has
    /// it ([`Then::Release`]).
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
pub struct TicketOf<W, T>(pub(super) T, PhantomData<fn() -> W>);

impl<W, T> TicketOf<W, T> {
    pub(super) const fn new(ticket: T) -> Self {
        Self(ticket, PhantomData)
    }
}

station_commands! {
    /// Send this frame.
    Frame frame (given: GivenFrame<B>) ->
        /// The frame came to this and what follows it is done. Here are a block for the next and
        /// the places of its keys.
        Frame (end: FrameEnd, block: B, rooms: EmptyRooms);
    /// Ask the access point for an agreement. The TID is sent nothing from the moment on at which the
    /// request may go until its [`Self::Agreement`]; one that ended before it was written rested for
    /// nothing.
    Ask ask (asked: AgreementAsk, how: SaysHow) ->
        /// The request came to this.
        Asked (end: FrameEnd);
    /// The negotiation of the TID ended so, or its agreement: its data goes on. It is said at every
    /// end of a negotiation, refused, unanswered and not delivered too.
    Agreement agreement (tid: WmmUserPriority, agreed: Agreed) ->
        /// It is so.
        Agreed ();
    /// Watch these TIDs: which wants an agreement, and whose is idle.
    Watch watch (of: Priorities) ->
        /// This is so.
        Watched (what: Watched);
    /// The link is so. One that is made rests until its [`Self::Release`], and its place carries no
    /// link before: a controller that links again waited for the end of [`Self::Unlink`].
    Link link (room: LinkRoom<K>) ->
        /// The link is as it was told, and here is its place for the next word.
        Linked (done: Done, room: EmptyLinkRoom<K>);
    /// The link ends, and its keys with it.
    Unlink unlink () ->
        /// The link ended, and none of its keys is installed.
        Unlinked ();
    /// The link's data goes, at once, which ends a silence too, or as the access point shows that it has
    /// our Message 4.
    Release release (when: LetGo) ->
        /// The link is open, whatever opened it; or it ended, or there was none.
        Released (done: Done);
    /// The network leaves its channel, and asked its stations for silence until then (IEEE Std
    /// 802.11-2024, 11.8.9): from its taking on nothing of the station's goes there, the link's data and
    /// the controller's own frames as little as the engine's, which rest, and end by their time. What
    /// comes is taken. It lasts until its [`Self::Release`], the link's end, or a frame of the access
    /// point's behind the port's move for good. The engine is silent by itself from such a move to that
    /// frame, whether it was asked to or not.
    Rest rest () ->
        /// The station is silent; or there was no link.
        Rested (done: Done);
    /// The interface receives this.
    Receive receive (rule: StationReceive<K>, protection: InterfaceProtection)
        -> Receives (done: Done);
    /// The interface's HE state.
    He he (state: StationHe) -> He (done: Done);
    /// The most that the station's network lets it send at. It outlasts [`Self::Stop`]: the station takes it back as it
    /// leaves.
    Power power (limit: NetworkPower) -> Power (done: Done);
    /// The network is silent in this interval next, in none when there is none, and in nothing that was
    /// said before (IEEE Std 802.11-2024, 11.8.3). Every exchange of the station's on the network's
    /// channel ends by its beginning, and none begins within it; what was held back goes behind it,
    /// its attempts and its window as they were. It ends by itself, and with the link. What comes is
    /// taken and acknowledged within it too: no MAC of ours is silent of itself.
    Quiet quiet (next: Option<QuietInterval>) ->
        /// It is so; or there was no link.
        Quiet (done: Done);
    /// The station leaves the access point's channel, or came back: the engine tells the access
    /// point so. From the word that it leaves on its link's data rests, and goes again from the
    /// word that it is back, whatever becomes of that word.
    Is is (at: StationIs, how: SaysHow) ->
        /// The access point was told so far where the station is.
        Is (end: FrameEnd);
    /// Wait until this is so.
    Idles idles (of: Idles) ->
        /// It is, or the link ended, there was none, or the data does not flow.
        Idle ();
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
    watch: Place<TicketOf<kind::Watch, T>>,
    link: Place<(TicketOf<kind::Link, T>, Done, EmptyLinkRoom<K>)>,
    unlink: Place<TicketOf<kind::Unlink, T>>,
    release: Place<(TicketOf<kind::Release, T>, Released)>,
    rest: Place<(TicketOf<kind::Rest, T>, Done)>,
    receive: Place<(TicketOf<kind::Receive, T>, Done)>,
    he: Place<(TicketOf<kind::He, T>, Done)>,
    power: Place<(TicketOf<kind::Power, T>, Done)>,
    quiet: Place<(TicketOf<kind::Quiet, T>, Done)>,
    is: Place<TicketOf<kind::Is, T>>,
    pub(super) idles: IdlesPlace<TicketOf<kind::Idles, T>>,
    /// What of the air a sleeper asks for.
    pub(super) air: LastAir,
    stop: StopPlace<TicketOf<kind::Stop, T>>,
    /// The places of the frame's keys that are empty again.
    rooms: EmptyRooms,
}

impl<T, B, K> StationLane<T, B, K> {
    /// Whether a command waits that ends on the air: a frame, or the interface's stop, which goes behind one; or the access
    /// point did not read that the station sleeps, which is to say then that it is home.
    pub(super) const fn waits(&self) -> bool {
        matches!(self.frame, FramePlace::Behind(..) | FramePlace::Lies(..))
            || matches!(self.stop, StopPlace::Waits(_) | StopPlace::Goes(_))
            || self.air.is_unread()
    }
}

/// What came of a release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Released {
    Ended(Done),
    /// It ends as the link is open, or over. What opens it lies with the link.
    Waits,
}

pub(super) enum Place<T> {
    Free,
    Taken(T),
}

impl<T> Place<T> {
    /// The ticket, when one lies here.
    pub(super) fn give(&mut self) -> Option<T> {
        match core::mem::replace(self, Self::Free) {
            Self::Taken(ticket) => Some(ticket),
            Self::Free => None,
        }
    }
}

/// What a station that is to sleep waits for.
pub(super) enum IdlesPlace<T> {
    Free,
    Waits(T, Idles),
    Over(T),
}

impl<T> IdlesPlace<T> {
    /// The ticket, when one lies here.
    fn give(&mut self) -> Option<T> {
        match core::mem::replace(self, Self::Free) {
            Self::Waits(ticket, _) | Self::Over(ticket) => Some(ticket),
            Self::Free => None,
        }
    }
}

/// The stop of the interface.
pub(super) enum StopPlace<T> {
    Free,
    /// It waits for the frame that was given before.
    Waits(T),
    /// What the interface had goes.
    Goes(T),
}

impl<T> StopPlace<T> {
    /// The ticket, when one lies here.
    pub(super) fn give(&mut self) -> Option<T> {
        match core::mem::replace(self, Self::Free) {
            Self::Waits(ticket) | Self::Goes(ticket) => Some(ticket),
            Self::Free => None,
        }
    }
}

/// The frame that a controller gave, from its taking to the telling of its end.
pub(super) enum FramePlace<T, B> {
    Free,
    /// The pairwise key that goes before it is being written.
    Behind(T, GivenFrame<B>),
    /// It lies in the port, and this follows it.
    Lies(T, Then),
    /// It came to this, and what follows it is being done.
    Follows(T, FrameEnd, Following),
    /// All of it is done, and its end is told with a block for the next frame. The frame's own buffer is free by
    /// then, but for a frame that was given up behind others of its list; the network is lent none of the last
    /// [`OWN_BLOCKS`](super::Parts::OWN_BLOCKS). Where none is free, one comes back as a chain is settled, as a frame
    /// is withdrawn or as the network answers a loan. Each of them is a section of the data, and whoever runs one
    /// asks for the ends behind it again (`give_ends` of the runtime).
    Ended(T, FrameEnd),
    /// It was not laid, and this is done behind it all the same.
    Refused(T, Unsent, B, Behind),
}

/// What is done behind a frame that was not laid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Behind {
    Nothing,
    /// The link ends.
    Unlink,
}

/// What is being done behind a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Following {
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
            && free(&self.watch)
            && free(&self.link)
            && free(&self.unlink)
            && free(&self.release)
            && free(&self.rest)
            && free(&self.receive)
            && free(&self.he)
            && free(&self.power)
            && free(&self.quiet)
            && free(&self.is)
            && matches!(self.idles, IdlesPlace::Free)
    }

    /// The place of a pairwise key is empty again. It is of a frame that is here; `Some`: of none.
    pub(super) fn keep(&mut self, room: EmptyKeyRoom) -> Option<EmptyKeyRoom> {
        if matches!(self.frame, FramePlace::Free) || self.rooms.pairwise.is_some() {
            return Some(room);
        }
        self.home(|rooms| rooms.and_pairwise(room));
        None
    }

    /// Another of the frame's places is empty again.
    fn home(&mut self, with: impl FnOnce(EmptyRooms) -> EmptyRooms) {
        self.rooms.home(with);
    }

    /// The keys that would have followed a frame do not come ([`EmptyRooms::of`]).
    fn rooms_of(&mut self, then: Then) {
        self.rooms.of(then);
    }
}

impl EmptyRooms {
    /// Another place is empty again.
    pub(super) fn home(&mut self, with: impl FnOnce(Self) -> Self) {
        *self = with(core::mem::replace(self, Self::NONE));
    }

    /// The keys that would have followed a frame do not come: they are erased, and their places are
    /// empty.
    pub(super) fn of(&mut self, then: Then) {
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
pub(super) fn erased_word(mut room: GroupRoom) -> EmptyGroupRoom {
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
            watch: Place::Free,
            link: Place::Free,
            unlink: Place::Free,
            release: Place::Free,
            rest: Place::Free,
            receive: Place::Free,
            he: Place::Free,
            power: Place::Free,
            quiet: Place::Free,
            is: Place::Free,
            idles: IdlesPlace::Free,
            air: LastAir::NONE,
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
    fn command<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        command: StationCommand<T, P::Block, P::Caps>,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest;

    /// Do what follows a frame that ended, and what a frame waits for that a key goes before. A
    /// pump asks behind each section, before [`Self::ended`]: what is left to do.
    fn follows<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest;

    /// The next command that ended, with its ticket. A pump asks behind each section, until there
    /// is none.
    fn ended(&mut self, port: &mut P) -> Option<StationEnd<T, P::Block, P::Caps>>;
}

/// The commands of a station, taken and given by its engine, whichever other interface it has.
macro_rules! commanded {
    () => {
        fn command<X: Surrounds<'id, P, PEERS, MSDU>>(
            &mut self,
            command: StationCommand<T, P::Block, P::Caps>,
            turn: &mut Turn<'_, P, X>,
        ) -> Rest {
            take(self, command, turn)
        }

        fn follows<X: Surrounds<'id, P, PEERS, MSDU>>(
            &mut self,
            turn: &mut Turn<'_, P, X>,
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
    Pace: RateControl,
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
        StationParts<'r, 'id, P, Pace, GROUPS, AGREEMENTS, STAGING, WINDOW, T>,
        PEERS,
        LENT,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
    >
where
    StationParts<'r, 'id, P, Pace, GROUPS, AGREEMENTS, STAGING, WINDOW, T>:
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
    A: AccessPointTickets,
    Pace: RateControl,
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
        Pace,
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
        A,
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
    Pace: RateControl,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
>(
    parts: &'s mut S,
) -> &'s mut Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>
where
    S: Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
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
    X: Surrounds<'id, P, PEERS, MSDU>,
    Pace: RateControl,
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
    turn: &mut Turn<'_, P, X>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    match command {
        StationCommand::Frame(ticket, mut frame) => {
            let plane = &mut part(&mut engine.parts).plane;
            if let Some(linked) = plane.linked_mut(PeerOf::ACCESS_POINT) {
                match frame.then {
                    Then::Unlink | Then::Farewell => linked.kept.carriage.hold(turn.now),
                    Then::Release => linked.kept.carriage.message_goes(),
                    Then::Nothing | Then::Keys(_) => {}
                }
            }
            let keys = core::mem::replace(&mut frame.before, FrameKeys::NONE);
            engine.parts.lane().frame = FramePlace::Behind(ticket, frame);
            let rest = installs(engine, keys, turn);
            return rest.and(follow(engine, turn));
        }
        StationCommand::Is(ticket, is, how) => {
            engine.parts.lane().is = Place::Taken(ticket);
            engine.parts.lane().air.says(is);
            let data = engine.data;
            let station = part(&mut engine.parts);
            let flows = data == Data::Flowing;
            match station.plane.linked_mut(PeerOf::ACCESS_POINT) {
                Some(linked) if flows => {
                    let says = match is {
                        StationIs::Away => {
                            linked.kept.carriage.leaves(turn.now);
                            StaPowerManagement::PowerSave
                        }
                        StationIs::Home => {
                            linked.is_home(turn.now);
                            StaPowerManagement::Active
                        }
                    };
                    station.says = Says::Yet(says, how);
                }
                Some(_) | None => station.says = Says::Ended(Fate::Unsent),
            }
        }
        StationCommand::Ask(ticket, ask, how) => {
            part(&mut engine.parts).asks(PeerOf::ACCESS_POINT, Question::Agreement(ask), how);
            engine.parts.lane().ask = Place::Taken(ticket);
        }
        StationCommand::Agreement(ticket, tid, agreed) => {
            let whose = (PeerOf::ACCESS_POINT, tid);
            let agreed = (agreed, turn.now);
            part(&mut engine.parts).agreed(turn.port, turn.events, whose, agreed);
            engine.parts.lane().agreement = Place::Taken(ticket);
        }
        StationCommand::Watch(ticket, of) => {
            part(&mut engine.parts).watch(PeerOf::ACCESS_POINT, of);
            engine.parts.lane().watch = Place::Taken(ticket);
            return Rest::Event;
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
        StationCommand::Release(ticket, LetGo::Now) => {
            let (done, rest) = release(engine, turn);
            engine.parts.lane().release = Place::Taken((ticket, Released::Ended(done)));
            return rest;
        }
        StationCommand::Release(ticket, LetGo::FromRest) => {
            let plane = &mut part(&mut engine.parts).plane;
            let done = match plane.linked_mut(PeerOf::ACCESS_POINT) {
                Some(linked) => {
                    linked.is_over(Silence::Rests, turn.now);
                    Done::Done
                }
                None => Done::Stopped,
            };
            engine.parts.lane().release = Place::Taken((ticket, Released::Ended(done)));
        }
        StationCommand::Release(ticket, LetGo::AsShown) => {
            engine.parts.lane().release = Place::Taken((ticket, Released::Waits));
        }
        StationCommand::Rest(ticket) => {
            let flows = engine.data == Data::Flowing;
            let plane = &mut part(&mut engine.parts).plane;
            let done = match plane.linked_mut(PeerOf::ACCESS_POINT) {
                Some(linked) if flows => {
                    linked.kept.carriage.is_silenced(Silence::Rests, turn.now);
                    Done::Done
                }
                Some(_) | None => Done::Stopped,
            };
            engine.parts.lane().rest = Place::Taken((ticket, done));
        }
        StationCommand::Receive(ticket, rule, protection) => {
            let done = receives(engine, &rule, protection, turn.port);
            engine.parts.lane().receive = Place::Taken((ticket, done));
        }
        StationCommand::He(ticket, he) => {
            let done = match engine.data {
                Data::Flowing => {
                    turn.port.set_values(ValueCommand::SetHe(he));
                    Done::Done
                }
                Data::Stopped | Data::Rested => Done::Stopped,
            };
            engine.parts.lane().he = Place::Taken((ticket, done));
        }
        StationCommand::Power(ticket, limit) => {
            let done = match engine.data {
                Data::Flowing => {
                    turn.port.set_values(ValueCommand::SetPower(limit));
                    Done::Done
                }
                Data::Stopped | Data::Rested => Done::Stopped,
            };
            engine.parts.lane().power = Place::Taken((ticket, done));
        }
        StationCommand::Quiet(ticket, next) => {
            let flows = engine.data == Data::Flowing;
            let plane = &mut part(&mut engine.parts).plane;
            let done = match plane.linked(PeerOf::ACCESS_POINT) {
                Some(_) if flows => {
                    plane.quiet_is(next);
                    Done::Done
                }
                Some(_) | None => Done::Stopped,
            };
            engine.parts.lane().quiet = Place::Taken((ticket, done));
        }
        StationCommand::Idles(ticket, of) => {
            engine.parts.lane().idles_ask(ticket, of, turn.now);
            return follow(engine, turn);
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
    X: Surrounds<'id, P, PEERS, MSDU>,
    Pace: RateControl,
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
    turn: &mut Turn<'_, P, X>,
) -> (Done, Rest)
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let Some(mut data) = engine.interface() else {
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
                rates: link.rates,
            };
            let rest = free.link(link, Carrying::Held, turn);
            // The link's controller is here with it, and its first word goes behind the HE state,
            // which the controller of the station gives before the link.
            if let Some(report) = part(&mut engine.parts).sounding_report(PeerOf::ACCESS_POINT) {
                turn.port
                    .set_values(ValueCommand::SetSoundingReport(report));
            }
            (Done::Done, rest)
        }
        // The controller waited for the end of its last link.
        (LinkFacts::Made(_), PeerPlace::Linked(_)) => (Done::Stopped, Rest::Event),
        (LinkFacts::Follows(bss), _) => {
            part(&mut engine.parts).plane.follow(*bss, turn.port);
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
    Pace: RateControl,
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
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let Some(mut data) = engine.interface() else {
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
    X: Surrounds<'id, P, PEERS, MSDU>,
    Pace: RateControl,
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
    turn: &mut Turn<'_, P, X>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let mut rest = Rest::Event;
    if let Some(room) = keys.group {
        let flows = engine.data == Data::Flowing;
        let station = part(&mut engine.parts);
        let linked = station.plane.linked(PeerOf::ACCESS_POINT).is_some();
        if flows && linked {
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
    if !station.writes(PeerOf::ACCESS_POINT)
        && let Some(mut data) = engine.interface()
        && let PeerPlace::Linked(peer) = data.access_point()
    {
        let (written, earlier) = match peer.into_key() {
            KeyPlace::Empty(place) => place.install(room, turn),
            KeyPlace::Installed(place) => place.renew(room, turn),
            // Asked above, and nothing was written since.
            KeyPlace::Writing(_) => (Rest::Event, None),
        };
        engine.key_home(PeerOf::ACCESS_POINT.peer(), earlier);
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
    X: Surrounds<'id, P, PEERS, MSDU>,
    Pace: RateControl,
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
    turn: &mut Turn<'_, P, X>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let rest = follow_frame(engine, turn);
    part(&mut engine.parts).watched(PeerOf::ACCESS_POINT, turn.now);
    if let IdlesPlace::Waits(..) = engine.parts.lane().idles {
        let peer = PeerOf::<Station, 1>::ACCESS_POINT.peer();
        let waits = more_than(&engine.queues, turn.port, peer, 0);
        engine.parts.lane().idles_look(waits, turn.now);
    }
    let lane = engine.parts.lane();
    let ticket = match core::mem::replace(&mut lane.stop, StopPlace::Free) {
        StopPlace::Waits(ticket) if !lane.sends() => ticket,
        stop => {
            lane.stop = stop;
            return rest;
        }
    };
    lane.stop = StopPlace::Goes(ticket);
    if let Some(mut data) = engine.interface()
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
    X: Surrounds<'id, P, PEERS, MSDU>,
    Pace: RateControl,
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
    turn: &mut Turn<'_, P, X>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    let mut rest = Rest::Event;
    // A frame has three steps at most: laid, ended, followed.
    loop {
        // Looked at where it lies: none is given in nearly every pass.
        if let FramePlace::Free = engine.parts.lane().frame {
            return rest;
        }
        let station = part(&mut engine.parts);
        let sent = station.given.at(LINE.widen()).ended();
        let sent = sent.map(|(_, _, fate)| fate);
        let writes = station.writes(PeerOf::ACCESS_POINT);
        let unlinked = station.unlinked(PeerOf::ACCESS_POINT);
        let linked = station.plane.linked(PeerOf::ACCESS_POINT);
        let carries = linked.is_some_and(|linked| linked.kept.carriage.is() == Carrying::Carrying);
        let lane = engine.parts.lane();
        match core::mem::replace(&mut lane.frame, FramePlace::Free) {
            FramePlace::Behind(ticket, frame) if !writes => {
                let whose = (LINE, Some(PeerOf::ACCESS_POINT));
                let when = (engine.data, turn.now);
                let laid = part(&mut engine.parts).lay_given(turn.port, frame, whose, when);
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
                    // The access point opened the link by a frame under the key: it has this one.
                    (Then::Release, _) if carries => {
                        lane.frame = FramePlace::Ended(ticket, FrameEnd::Delivered);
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
    X: Surrounds<'id, P, PEERS, MSDU>,
    Pace: RateControl,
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
    turn: &mut Turn<'_, P, X>,
) -> Rest
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    if let Some(mut data) = engine.interface()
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
    X: Surrounds<'id, P, PEERS, MSDU>,
    Pace: RateControl,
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
    turn: &mut Turn<'_, P, X>,
) -> (Done, Rest)
where
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
        + Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    if let Some(mut data) = engine.interface()
        && let PeerPlace::Linked(mut peer) = data.access_point()
    {
        return (Done::Done, peer.release(turn));
    }
    (Done::Stopped, Rest::Event)
}

/// The end of every command of the station that was not asked for, given to `end` behind the
/// installation's retirement ([`Engine::ends`]).
pub(super) fn station_ends<
    'r,
    'id: 'r,
    P: ReceivePort<'id>,
    T,
    B,
    Pace: RateControl,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
>(
    station: &mut Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>,
    lane: &mut StationLane<T, B, P::Caps>,
    end: &mut impl FnMut(StationEnd<T, (), P::Caps>),
) {
    const STOPPED: FrameEnd = FrameEnd::NotSent(Unsent::Stopped);
    let sent = station.given.at(LINE.widen()).ended();
    let asked = match station.query(PeerOf::ACCESS_POINT) {
        Query::Ended(fate) => fate.into(),
        Query::Nothing | Query::Waits(..) | Query::Written(..) => STOPPED,
    };
    let said = match station.says {
        Says::Ended(fate) => fate.into(),
        Says::Nothing | Says::Yet(..) | Says::Written => STOPPED,
    };
    let frame = core::mem::replace(&mut lane.frame, FramePlace::Free);
    if let Some((ticket, came)) = frame.leaves(sent.map(|(_, _, fate)| fate), &mut lane.rooms) {
        let rooms = core::mem::replace(&mut lane.rooms, EmptyRooms::NONE);
        end(StationEnd::Frame(ticket, came, (), rooms));
    }
    if let Some((ticket, done, room)) = lane.link.give() {
        end(StationEnd::Linked(ticket, done, room));
    }
    if let Some((ticket, came)) = lane.release.give() {
        let done = match came {
            Released::Ended(done) => done,
            Released::Waits => Done::Stopped,
        };
        end(StationEnd::Released(ticket, done));
    }
    if let Some((ticket, done)) = lane.rest.give() {
        end(StationEnd::Rested(ticket, done));
    }
    if let Some((ticket, done)) = lane.receive.give() {
        end(StationEnd::Receives(ticket, done));
    }
    if let Some((ticket, done)) = lane.he.give() {
        end(StationEnd::He(ticket, done));
    }
    if let Some((ticket, done)) = lane.power.give() {
        end(StationEnd::Power(ticket, done));
    }
    if let Some((ticket, done)) = lane.quiet.give() {
        end(StationEnd::Quiet(ticket, done));
    }
    if let Some(ticket) = lane.agreement.give() {
        end(StationEnd::Agreed(ticket));
    }
    if let Some(ticket) = lane.watch.give() {
        end(StationEnd::Watched(ticket, Watched::Over));
    }
    if let Some(ticket) = lane.unlink.give() {
        end(StationEnd::Unlinked(ticket));
    }
    if let Some(ticket) = lane.ask.give() {
        end(StationEnd::Asked(ticket, asked));
    }
    if let Some(ticket) = lane.is.give() {
        end(StationEnd::Is(ticket, said));
    }
    if let Some(ticket) = lane.idles.give() {
        end(StationEnd::Idle(ticket));
    }
    // The last, as in a run.
    if let Some(ticket) = lane.stop.give() {
        end(StationEnd::Stopped(ticket));
    }
}

/// The next command that ended.
fn give<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    T,
    Pace: RateControl,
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
    S: Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
        + HasLane<T, P::Block, P::Caps>,
{
    let station = part(&mut engine.parts);
    let asked = station.question_end(PeerOf::ACCESS_POINT, engine.data);
    let said = match station.says {
        Says::Ended(fate) => Some(fate),
        Says::Nothing | Says::Yet(..) | Says::Written => None,
    };
    let linked = station.plane.linked(PeerOf::ACCESS_POINT);
    let link = linked.map(|linked| linked.kept.carriage.is());
    let unlinked = station.unlinked(PeerOf::ACCESS_POINT);
    let flows = link.is_some() && engine.data == Data::Flowing;
    let watched = station.says_watched(PeerOf::ACCESS_POINT, engine.data);
    let lane = engine.parts.lane();
    if let Some((ticket, done, room)) = lane.link.give() {
        return Some(StationEnd::Linked(ticket, done, room));
    }
    let released = match (&lane.release, link) {
        (Place::Free, _) | (Place::Taken((_, Released::Waits)), Some(Carrying::Held)) => None,
        (Place::Taken((_, Released::Ended(done))), _) => Some(*done),
        (Place::Taken((_, Released::Waits)), Some(Carrying::Carrying)) => Some(Done::Done),
        (Place::Taken((_, Released::Waits)), None) => Some(Done::Stopped),
    };
    if let Some(done) = released
        && let Some((ticket, _)) = lane.release.give()
    {
        return Some(StationEnd::Released(ticket, done));
    }
    if let Some((ticket, done)) = lane.rest.give() {
        return Some(StationEnd::Rested(ticket, done));
    }
    if let Some((ticket, done)) = lane.receive.give() {
        return Some(StationEnd::Receives(ticket, done));
    }
    if let Some((ticket, done)) = lane.he.give() {
        return Some(StationEnd::He(ticket, done));
    }
    if let Some((ticket, done)) = lane.power.give() {
        return Some(StationEnd::Power(ticket, done));
    }
    if let Some((ticket, done)) = lane.quiet.give() {
        return Some(StationEnd::Quiet(ticket, done));
    }
    if let Some(ticket) = lane.agreement.give() {
        return Some(StationEnd::Agreed(ticket));
    }
    if let Some(what) = watched
        && let Some(ticket) = lane.watch.give()
    {
        return Some(StationEnd::Watched(ticket, what));
    }
    if unlinked && let Some(ticket) = lane.unlink.give() {
        return Some(StationEnd::Unlinked(ticket));
    }
    if let Some(end) = asked
        && let Some(ticket) = lane.ask.give()
    {
        part(&mut engine.parts).query_is(PeerOf::ACCESS_POINT, Query::Nothing);
        return Some(StationEnd::Asked(ticket, end));
    }
    if let Some(fate) = said
        && let Some(ticket) = lane.is.give()
    {
        part(&mut engine.parts).says = Says::Nothing;
        return Some(StationEnd::Is(ticket, fate.into()));
    }
    if let IdlesPlace::Over(_) | IdlesPlace::Waits(..) = &lane.idles
        && (matches!(lane.idles, IdlesPlace::Over(_)) || !flows)
        && let Some(ticket) = lane.idles.give()
    {
        return Some(StationEnd::Idle(ticket));
    }
    // Neither is there in nearly every pass, and what is on the air is asked for a stop alone.
    if let (FramePlace::Free, StopPlace::Free) = (&lane.frame, &lane.stop) {
        return None;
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
            // Without a block free, behind a later section ([`FramePlace::Ended`]).
            let Ok(block) = port.lend_block() else {
                lane.frame = FramePlace::Ended(ticket, end);
                return None;
            };
            let rooms = core::mem::replace(&mut lane.rooms, EmptyRooms::NONE);
            part(&mut engine.parts).given.at_mut(LINE.widen()).read();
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
    Pace: RateControl,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>
where
    P: ReceivePort<'id>,
{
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
}
