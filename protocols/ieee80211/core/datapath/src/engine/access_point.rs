//! What an access point's controller gives its engine, and what each command came to.
//!
//! As a station's ([`super::station`]): a command goes with its ticket, is taken in every state of
//! the data, and ends once, when its ticket comes back. An access point has many clients, so its
//! tickets are of four lanes, and each has a place of its own here:
//!
//! - **of the BSS** ([`BssTickets`]): its start, its stop, its protection, and [`GIVEN_FRAMES`] of
//!   frames, whomever they are for. A frame holds a block of the port, so the controller has as
//!   many of them as it has blocks. The beacons and the Probe Responses are the engine's own
//!   ([`super::beacons`]), from what the start says of the BSS;
//! - **of a client** ([`ClientCommand`]): its link, its release and its end, and what the engine
//!   knows of it and of the group's packet numbers, and what a TID of its has, one at a time;
//! - **of a client's questions** ([`QueryCommand`]): a [`Question`], which waits for a client that sleeps,
//!   ends when its fate is known, some minutes later at most, and holds back no command of the
//!   client's;
//! - **of a client's watch** ([`WatchCommand`]): out for as long as its TIDs have nothing to say.
//!
//! No order holds between two lanes. A controller that needs one waits for the end of the first.

use core::mem::MaybeUninit;
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::phy::LegacyRate;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, InterfaceProtection, InterfaceRole, ReceivePort, Received,
    RxHead, TsfIs, TsfNow, TsfStands,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::block_ack::Agreed;
use oer_protocols_ieee80211_wire::ap::profile::ApChannel;
use oer_protocols_ieee80211_wire::ap::{ApManagementRequest, parse_ap_management_request};
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_ieee80211_wire::frame::ManagementSubtype;
use oer_protocols_ieee80211_wire::protection::ApBssProtection;
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::Spp;

use super::beacons::{Bss, BssSays};
use super::group::{GroupKeyIs, GroupPeer, GroupTxKeyPlace, NewGroupLink};
use super::keys::{EmptyKeyRoom, erased};
use super::part::{
    AccessPointParts, Data, Has, HasClientLane, Keeps, OnAir, Part, SaysHow, on_air,
};
use super::radio::{Air, Announced, Leaves, Stays};
use super::room::{RoomOf, Roomed};
use super::station::{
    Behind, Done, EmptyRooms, Following, FrameClass, FrameEnd, FrameKeys, FramePlace, GivenFrame,
    Keys, Place, StopPlace, Then, TicketOf, Unsent, Watched, erased_word,
};
use super::{
    Carrying, Engine, EngineOfBoth, EnginePort, GroupPlaceNow, KeyPlace, LastHeard, Parts,
    PeerPlace, Query, Question, ReceiveRule, Rest, Surrounds, Turn, withdraw_own,
};
use crate::names::{Client, PeerOf, group};
use crate::own::{GIVEN_FRAMES, GivenLines};
use crate::plane::{BssData, ClientLink};
use oer_protocols_ieee80211_core_upper_mac::peers::PeerSet;

/// How a BSS protects its links.
pub enum BssKeys {
    /// It does not.
    Open,
    /// CCMP-128 with this handling of the A-MSDU-present bit, and this key of the group's, whose
    /// packet numbers begin with the run and advance so an MPDU.
    Ccmp128 {
        spp: Spp,
        key_id: GroupKeyId,
        key: BssKeyRoom,
    },
}

/// The place in which the key of a BSS's group crosses, filled: a static of the composition.
pub type BssKeyRoom = Occupied<'static, Ccmp128Key>;
/// The same, empty: the key in it was erased.
pub type EmptyBssKeyRoom = &'static mut MaybeUninit<Ccmp128Key>;

impl BssKeys {
    /// The place of the key, which is erased.
    fn erased(self) -> Option<EmptyBssKeyRoom> {
        match self {
            Self::Open => None,
            Self::Ccmp128 { key, .. } => Some(erased_group(key)),
        }
    }
}

/// The place of a group's key, which is erased.
fn erased_group(mut key: BssKeyRoom) -> EmptyBssKeyRoom {
    // Taking the value out leaves its octets: they are gone before.
    key.erase();
    let (_, empty) = key.vacate();
    empty
}

/// What a BSS is made of. The engine reads it in the place in which it came, for as long as the BSS
/// runs: no secret is among it.
pub struct BssFacts<K> {
    /// What its chains contend by.
    pub bss: BssData<K>,
    /// What the interface receives.
    pub rule: AccessPointReceive<K>,
    /// The rate of the frames to the group, a basic one, which every client receives (IEEE Std
    /// 802.11-2024, 10.6.5.3).
    pub group_rate: LegacyRate,
    /// The group's share of the air.
    pub window: super::GroupWindow,
    /// What it says of itself.
    pub says: BssSays,
}

/// The place of [`BssFacts`], filled: a static of the composition.
pub type BssRoom<K> = Occupied<'static, BssFacts<K>>;
/// The same, empty.
pub type EmptyBssRoom<K> = &'static mut MaybeUninit<BssFacts<K>>;

/// The place of a client's link, filled: a static of the composition.
pub type ClientRoom = Occupied<'static, ClientLink>;
/// The same, empty.
pub type EmptyClientRoom = &'static mut MaybeUninit<ClientLink>;

/// What became of a BSS that was to start.
pub enum Starts<K: 'static> {
    /// Its interface receives, its group is linked with its key, and its TSF runs, from this instant on:
    /// each target time of its beacons is counted from there. The place of its facts comes back with its
    /// stop.
    Started(Instant),
    /// It does not run, and nothing changed: here is the place of its facts.
    Refused(NotStarted, EmptyBssRoom<K>),
}

/// Why a BSS did not start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotStarted {
    /// The data does not flow.
    Stopped,
    /// The last one was not stopped.
    Runs,
}

/// A BSS's move to another channel (IEEE Std 802.11-2024, 11.8.8.2). Whoever orders it leaves the
/// clients that sleep the time to hear of it.
#[derive(Clone, Copy, Debug)]
pub struct BssSwitch {
    /// Where it goes: a channel that its advertisement can be sent on.
    pub target: ApChannel,
    /// Whether its clients may transmit until then.
    pub mode: ChannelSwitchMode,
    /// It is made at the first target time that is not before this.
    pub at: Instant,
}

/// What became of a [`BssSwitch`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Switches {
    /// Each beacon and Probe Response from now on announces it. From the target time at which the
    /// new channel begins ([`Announced::begins`]) nothing of the interface goes on the old one: it rests
    /// until the radio moved with it, or it stops.
    At(Announced),
    /// No beacon goes before it, or the last switch has begun: nothing changed.
    TooLate,
    /// No BSS runs, or its data does not flow.
    Stopped,
}

/// Whom a frame of an access point's controller is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameTo<const CLIENTS: usize> {
    /// This client. One that is sealed, or EAPOL, needs its link; another goes without one too.
    Client(Client<CLIENTS>),
    /// Everybody, or an address that has no client's place.
    Nobodys,
}

impl<const CLIENTS: usize> FrameTo<CLIENTS> {
    const fn client(self) -> Option<Client<CLIENTS>> {
        match self {
            Self::Client(client) => Some(client),
            Self::Nobodys => None,
        }
    }
}

/// The tickets of an access point's four lanes, whose types differ.
pub trait AccessPointTickets {
    type Bss;
    type Client;
    type Query;
    type Watch;
}

/// Of a caller that has no lanes: nothing.
impl AccessPointTickets for () {
    type Bss = ();
    type Client = ();
    type Query = ();
    type Watch = ();
}

/// The kinds of the BSS's commands, by their tickets.
pub mod bss_kind {
    /// Of [`BssCommand::Start`](super::BssCommand::Start).
    pub enum Start {}
    /// Of [`BssCommand::Protection`](super::BssCommand::Protection).
    pub enum Protection {}
    /// Of [`BssCommand::Switch`](super::BssCommand::Switch).
    pub enum Switch {}
    /// Of [`BssCommand::GroupKey`](super::BssCommand::GroupKey).
    pub enum GroupKey {}
    /// Of [`BssCommand::Closes`](super::BssCommand::Closes).
    pub enum Closes {}
    /// Of [`BssCommand::Stop`](super::BssCommand::Stop).
    pub enum Stop {}
}

/// The tickets of the BSS's lane: so many cells it has.
pub const BSS_COMMANDS: usize = GIVEN_FRAMES + 6;

/// The ticket of a frame, which names the frame's place too.
pub struct FrameTicket<T> {
    at: Index<GIVEN_FRAMES>,
    ticket: T,
}

impl<T> FrameTicket<T> {
    /// The frame's place among the controller's.
    pub const fn at(&self) -> Index<GIVEN_FRAMES> {
        self.at
    }
}

/// The tickets of the BSS's lane.
pub struct BssTickets<T> {
    pub frames: [FrameTicket<T>; GIVEN_FRAMES],
    pub start: TicketOf<bss_kind::Start, T>,
    pub protection: TicketOf<bss_kind::Protection, T>,
    pub switch: TicketOf<bss_kind::Switch, T>,
    pub group_key: TicketOf<bss_kind::GroupKey, T>,
    pub closes: TicketOf<bss_kind::Closes, T>,
    pub stop: TicketOf<bss_kind::Stop, T>,
}

impl<T> BssTickets<T> {
    /// Name every ticket of a lane.
    pub fn of(
        [
            first,
            second,
            third,
            fourth,
            start,
            protection,
            switch,
            group_key,
            closes,
            stop,
        ]: [T; BSS_COMMANDS],
    ) -> Self {
        let frame = |at, ticket| FrameTicket { at, ticket };
        Self {
            frames: [
                frame(Index::constant::<0>(), first),
                frame(Index::constant::<1>(), second),
                frame(Index::constant::<2>(), third),
                frame(Index::constant::<3>(), fourth),
            ],
            start: TicketOf::new(start),
            protection: TicketOf::new(protection),
            switch: TicketOf::new(switch),
            group_key: TicketOf::new(group_key),
            closes: TicketOf::new(closes),
            stop: TicketOf::new(stop),
        }
    }

    /// All of them again, for the lane's reunion.
    pub fn into_lane(self) -> [T; BSS_COMMANDS] {
        let [first, second, third, fourth] = self.frames.map(|frame| frame.ticket);
        [
            first,
            second,
            third,
            fourth,
            self.start.0,
            self.protection.0,
            self.switch.0,
            self.group_key.0,
            self.closes.0,
            self.stop.0,
        ]
    }
}

/// A command of the BSS, with its ticket.
pub enum BssCommand<T, B, K: 'static, const CLIENTS: usize> {
    /// Send this frame.
    Frame(FrameTicket<T>, FrameTo<CLIENTS>, GivenFrame<B>),
    /// The BSS is so: its rule is set, its group linked with its key, and its beacons go.
    Start(TicketOf<bss_kind::Start, T>, BssRoom<K>, BssKeys),
    /// Its members ask for this protection.
    Protection(TicketOf<bss_kind::Protection, T>, ApBssProtection),
    /// It moves to another channel: its beacons and Probe Responses say so until then. The last one
    /// said takes the place of the one before.
    Switch(TicketOf<bss_kind::Switch, T>, BssSwitch),
    /// The group's frames go under this key from the next one on, whose packet numbers begin anew. Each
    /// client has it already, beside the one before.
    GroupKey(TicketOf<bss_kind::GroupKey, T>, GroupKeyId, BssKeyRoom),
    /// The network closes: nothing of its controller's waits for a client that sleeps any more. What waits goes at once, and
    /// nothing is kept from here on. The data that is kept stays so, until its link ends. It is the first word of a stop,
    /// before the farewells; the next start keeps again.
    Closes(TicketOf<bss_kind::Closes, T>),
    /// The interface stops, whatever else goes on with the radio: the frames that were given before
    /// go or end by their time, then the receive rule goes off, every link ends with its keys, the
    /// group's too, and what the engine owed of its own is withdrawn. It is the last of a run's
    /// commands.
    Stop(TicketOf<bss_kind::Stop, T>),
}

/// What of a [`BssCommand`] lies in a lane beside its ticket.
pub enum BssWord<B, K: 'static, const CLIENTS: usize> {
    Frame(Index<GIVEN_FRAMES>, FrameTo<CLIENTS>, GivenFrame<B>),
    Start(BssRoom<K>, BssKeys),
    Protection(ApBssProtection),
    Switch(BssSwitch),
    GroupKey(GroupKeyId, BssKeyRoom),
    Closes,
    Stop,
}

impl<T, B, K, const CLIENTS: usize> BssCommand<T, B, K, CLIENTS> {
    /// The command parted, as it goes through a lane.
    pub fn part(self) -> (T, BssWord<B, K, CLIENTS>) {
        match self {
            Self::Frame(FrameTicket { at, ticket }, to, frame) => {
                (ticket, BssWord::Frame(at, to, frame))
            }
            Self::Start(ticket, room, keys) => (ticket.0, BssWord::Start(room, keys)),
            Self::Protection(ticket, protection) => (ticket.0, BssWord::Protection(protection)),
            Self::Switch(ticket, switch) => (ticket.0, BssWord::Switch(switch)),
            Self::GroupKey(ticket, key_id, key) => (ticket.0, BssWord::GroupKey(key_id, key)),
            Self::Closes(ticket) => (ticket.0, BssWord::Closes),
            Self::Stop(ticket) => (ticket.0, BssWord::Stop),
        }
    }

    /// The same behind the lane, which gives a ticket and a word out as they went in. It is the
    /// lane's alone to join what it parted.
    pub fn join((ticket, word): (T, BssWord<B, K, CLIENTS>)) -> Self {
        match word {
            BssWord::Frame(at, to, frame) => Self::Frame(FrameTicket { at, ticket }, to, frame),
            BssWord::Start(room, keys) => Self::Start(TicketOf::new(ticket), room, keys),
            BssWord::Protection(protection) => Self::Protection(TicketOf::new(ticket), protection),
            BssWord::Switch(switch) => Self::Switch(TicketOf::new(ticket), switch),
            BssWord::GroupKey(key_id, key) => Self::GroupKey(TicketOf::new(ticket), key_id, key),
            BssWord::Closes => Self::Closes(TicketOf::new(ticket)),
            BssWord::Stop => Self::Stop(TicketOf::new(ticket)),
        }
    }
}

/// The end of a command of the BSS, with its ticket.
pub enum BssEnd<T, B, K: 'static> {
    /// The frame came to this and what follows it is done. Here are a block for the next and the
    /// places of its keys.
    Frame(FrameTicket<T>, FrameEnd, B, EmptyRooms),
    /// With the place of the group's key, of a BSS that has one.
    Started(
        TicketOf<bss_kind::Start, T>,
        Starts<K>,
        Option<EmptyBssKeyRoom>,
    ),
    Protected(TicketOf<bss_kind::Protection, T>, Done),
    Switches(TicketOf<bss_kind::Switch, T>, Switches),
    /// No frame of the group goes under the key before any more, and here is the place of the new one's.
    /// `Done::Stopped`: no BSS with a key runs, or it stops, and the key does not go.
    GroupKeyed(TicketOf<bss_kind::GroupKey, T>, Done, EmptyBssKeyRoom),
    /// Nothing waits for a client that sleeps any more.
    Closes(TicketOf<bss_kind::Closes, T>),
    /// The interface is empty: it has no rule, no link and no key, and nothing of it lies in the
    /// port or is on the air. It is told behind the end of every other command, of each lane, and
    /// brings the place of the facts of the BSS that ran.
    Stopped(TicketOf<bss_kind::Stop, T>, Option<EmptyBssRoom<K>>),
}

/// What of a [`BssEnd`] lies in a lane beside its ticket.
pub enum BssEndWord<B, K: 'static> {
    Frame(Index<GIVEN_FRAMES>, FrameEnd, B, EmptyRooms),
    Started(Starts<K>, Option<EmptyBssKeyRoom>),
    Protected(Done),
    Switches(Switches),
    GroupKeyed(Done, EmptyBssKeyRoom),
    Closes,
    Stopped(Option<EmptyBssRoom<K>>),
}

impl<T, B, K> BssEnd<T, B, K> {
    /// The end parted, as [`BssCommand::part`].
    pub fn part(self) -> (T, BssEndWord<B, K>) {
        match self {
            Self::Frame(FrameTicket { at, ticket }, end, block, rooms) => {
                (ticket, BssEndWord::Frame(at, end, block, rooms))
            }
            Self::Started(ticket, starts, room) => (ticket.0, BssEndWord::Started(starts, room)),
            Self::Protected(ticket, done) => (ticket.0, BssEndWord::Protected(done)),
            Self::Switches(ticket, switches) => (ticket.0, BssEndWord::Switches(switches)),
            Self::GroupKeyed(ticket, done, room) => (ticket.0, BssEndWord::GroupKeyed(done, room)),
            Self::Closes(ticket) => (ticket.0, BssEndWord::Closes),
            Self::Stopped(ticket, room) => (ticket.0, BssEndWord::Stopped(room)),
        }
    }

    /// The same behind the lane, as [`BssCommand::join`].
    pub fn join((ticket, word): (T, BssEndWord<B, K>)) -> Self {
        match word {
            BssEndWord::Frame(at, end, block, rooms) => {
                Self::Frame(FrameTicket { at, ticket }, end, block, rooms)
            }
            BssEndWord::Started(starts, room) => Self::Started(TicketOf::new(ticket), starts, room),
            BssEndWord::Protected(done) => Self::Protected(TicketOf::new(ticket), done),
            BssEndWord::Switches(switches) => Self::Switches(TicketOf::new(ticket), switches),
            BssEndWord::GroupKeyed(done, room) => {
                Self::GroupKeyed(TicketOf::new(ticket), done, room)
            }
            BssEndWord::Closes => Self::Closes(TicketOf::new(ticket)),
            BssEndWord::Stopped(room) => Self::Stopped(TicketOf::new(ticket), room),
        }
    }
}

/// What is commanded of a client.
pub enum ClientWord {
    /// Its link is so. It rests until its [`Self::Release`], and its place carries no link before:
    /// a controller that links again waited for the end of [`Self::Unlink`]. Behind the BSS's stop
    /// none is made.
    Link(ClientRoom),
    /// The link's data goes.
    Release,
    /// The link ends, and its key with it.
    Unlink,
    /// What the engine knows and the controller decides by.
    Reads,
    /// The negotiation of the TID ended so, or its agreement: its data goes on.
    Agreement(WmmUserPriority, Agreed),
}

/// What a controller reads of a client and of the group, as the engine takes the command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientReading {
    pub heard: LastHeard,
    /// The last packet number that the group's key gave a frame, for a client that joins: the
    /// receive sequence counter of its Message 3 (IEEE Std 802.11-2024, 12.7.2). Each frame draws
    /// its number as it goes, so one that lies here yet is above it, and the client takes it.
    pub group: CcmpPacketNumber,
}

/// A command of one client, with the client's ticket.
pub struct ClientCommand<T, const CLIENTS: usize> {
    pub client: Client<CLIENTS>,
    pub ticket: T,
    pub word: ClientWord,
}

/// What a [`ClientWord`] came to.
pub enum ClientEndWord {
    /// The link is as it was told, and here is its place for the next word.
    Linked(Done, EmptyClientRoom),
    Released(Done),
    /// The link ended, and its key is not installed.
    Unlinked,
    /// This, of a client that is linked.
    Reads(Option<ClientReading>),
    /// It is so.
    Agreed,
}

/// The end of a [`ClientCommand`], with its ticket.
pub struct ClientEnd<T, const CLIENTS: usize> {
    pub client: Client<CLIENTS>,
    pub ticket: T,
    pub word: ClientEndWord,
}

/// What a client is asked or told. It goes no more from `how`'s moment on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueryWord {
    pub question: Question,
    pub how: SaysHow,
}

/// Ask a client.
pub struct QueryCommand<T, const CLIENTS: usize> {
    pub client: Client<CLIENTS>,
    pub ticket: T,
    pub word: QueryWord,
}

/// What the frame of a [`QueryCommand`] came to, with its ticket.
pub struct QueryEnd<T, const CLIENTS: usize> {
    pub client: Client<CLIENTS>,
    pub ticket: T,
    pub end: FrameEnd,
}

/// Watch these TIDs of a client, as a station's controller does of its access point
/// ([`StationCommand::Watch`](super::StationCommand::Watch)). It has a ticket of its own, since it is out for as
/// long as there is nothing to say.
pub struct WatchCommand<T, const CLIENTS: usize> {
    pub client: Client<CLIENTS>,
    pub ticket: T,
    pub word: WatchWord,
}

/// Which TIDs of a client are watched.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WatchWord {
    pub of: Priorities,
}

/// What the client's TIDs have to say, with the ticket of the [`WatchCommand`].
pub struct WatchEnd<T, const CLIENTS: usize> {
    pub client: Client<CLIENTS>,
    pub ticket: T,
    pub what: Watched,
}

/// A start that was taken: its ticket, what became of it and the place of its key, empty.
type Started<T, K> = (
    TicketOf<bss_kind::Start, T>,
    Starts<K>,
    Option<EmptyBssKeyRoom>,
);

/// Where the group's new key stands, that its controller gave.
enum GroupKeyPlace<T> {
    Free,
    /// The key before leaves, behind the last frame that goes under it.
    Waits(TicketOf<bss_kind::GroupKey, T>, GroupKeyId, BssKeyRoom),
    Ended(TicketOf<bss_kind::GroupKey, T>, Done, EmptyBssKeyRoom),
}

impl<T> GroupKeyPlace<T> {
    /// The end of the key, where nothing of the group goes any more: its ticket, what became of it and its
    /// place.
    fn leaves(self) -> Option<(TicketOf<bss_kind::GroupKey, T>, Done, EmptyBssKeyRoom)> {
        match self {
            Self::Free => None,
            Self::Waits(ticket, _, key) => Some((ticket, Done::Stopped, erased_group(key))),
            Self::Ended(ticket, done, room) => Some((ticket, done, room)),
        }
    }
}

/// The BSS, while it runs: from its start until the end of its stop is told, whatever became of the
/// radio meanwhile.
pub(super) enum BssIs<K: 'static> {
    Nothing,
    Runs(Bss<K>),
}

/// Whether a received unit asks for a network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Looked {
    ForANetwork,
    ForAnother,
}

/// The place of a client's command that has not ended.
enum ClientPlace<T> {
    Free,
    Linked(T, Done, EmptyClientRoom),
    Released(T, Done),
    /// Its link ends.
    Unlinks(T),
    Reads(T, Option<ClientReading>),
    Agreed(T),
}

/// The places of what a client's controller asked and what has not ended.
struct ClientCell<T: AccessPointTickets> {
    command: ClientPlace<T::Client>,
    query: Place<T::Query>,
    watch: Place<T::Watch>,
}

/// The place of a frame, whom it is for, and the places of its keys that are empty again.
struct FrameCell<T, B, const CLIENTS: usize> {
    to: FrameTo<CLIENTS>,
    place: FramePlace<T, B>,
    rooms: EmptyRooms,
}

/// The commands of an access point that were taken and have not ended, a place a ticket. What a
/// command does lies with what it changes.
///
/// What it has a frame and a client lies in a place of its own each, so that no frame of a call has them all.
pub struct AccessPointLane<'r, T: AccessPointTickets, B, K: 'static, const CLIENTS: usize> {
    frames: [Occupied<'r, FrameCell<T::Bss, B, CLIENTS>>; GIVEN_FRAMES],
    pub(super) bss: BssIs<K>,
    start: Place<Started<T::Bss, K>>,
    protection: Place<(TicketOf<bss_kind::Protection, T::Bss>, Done)>,
    switch: Place<(TicketOf<bss_kind::Switch, T::Bss>, Switches)>,
    group_key: GroupKeyPlace<T::Bss>,
    closes: Place<TicketOf<bss_kind::Closes, T::Bss>>,
    /// How many switches were ordered, wrapping: it tells an announcement from the next.
    orders: u32,
    pub(super) stop: StopPlace<TicketOf<bss_kind::Stop, T::Bss>>,
    clients: [Occupied<'r, ClientCell<T>>; CLIENTS],
    /// Whose place holds a command, whose a question and whose a watch: the ends are looked for in those places
    /// alone, behind each section.
    commands: PeerSet<CLIENTS>,
    queries: PeerSet<CLIENTS>,
    watches: PeerSet<CLIENTS>,
}

/// The places of an [`AccessPointLane`], of its frames and of its clients.
pub struct AccessPointLaneRoom<'r, T: AccessPointTickets, B, K: 'static, const CLIENTS: usize> {
    lane: MaybeUninit<AccessPointLane<'r, T, B, K, CLIENTS>>,
    frames: [MaybeUninit<FrameCell<T::Bss, B, CLIENTS>>; GIVEN_FRAMES],
    clients: [MaybeUninit<ClientCell<T>>; CLIENTS],
}

impl<'r, T: AccessPointTickets, B, K, const CLIENTS: usize> Roomed
    for AccessPointLane<'r, T, B, K, CLIENTS>
{
    type Room = AccessPointLaneRoom<'r, T, B, K, CLIENTS>;
    const EMPTY: Self::Room = AccessPointLaneRoom {
        lane: MaybeUninit::uninit(),
        frames: [const { MaybeUninit::uninit() }; GIVEN_FRAMES],
        clients: [const { MaybeUninit::uninit() }; CLIENTS],
    };
}

impl<'r, T: AccessPointTickets, B, K, const CLIENTS: usize> AccessPointLane<'r, T, B, K, CLIENTS> {
    /// No command, in `room`.
    // Of its own, so that the frames of an engine's making do not add up in one.
    #[inline(never)]
    pub(super) fn new(room: &'r mut RoomOf<Self>) -> Occupied<'r, Self> {
        let AccessPointLaneRoom {
            lane,
            frames,
            clients,
        } = room;
        Occupied::fill(
            lane,
            Self {
                frames: frames.each_mut().map(|place| {
                    let empty = FrameCell {
                        to: FrameTo::Nobodys,
                        place: FramePlace::Free,
                        rooms: EmptyRooms::NONE,
                    };
                    Occupied::fill(place, empty)
                }),
                bss: BssIs::Nothing,
                start: Place::Free,
                protection: Place::Free,
                switch: Place::Free,
                group_key: GroupKeyPlace::Free,
                closes: Place::Free,
                orders: 0,
                stop: StopPlace::Free,
                clients: clients.each_mut().map(|place| {
                    let empty = ClientCell {
                        command: ClientPlace::Free,
                        query: Place::Free,
                        watch: Place::Free,
                    };
                    Occupied::fill(place, empty)
                }),
                commands: PeerSet::EMPTY,
                queries: PeerSet::EMPTY,
                watches: PeerSet::EMPTY,
            },
        )
    }

    /// Whether `view`, a unit that came to the interface at `own`, is of somebody who looks for a
    /// network: such a request the BSS answers itself, or nobody.
    pub(super) fn looked_for<M>(
        &mut self,
        view: &Received<'_, M>,
        own: IndividualAddress,
    ) -> Looked {
        let RxHead::Frame(header) = view.head else {
            return Looked::ForAnother;
        };
        if !header.control.is_management_frame()
            || header.control.management_subtype() != ManagementSubtype::ProbeRequest
        {
            return Looked::ForAnother;
        }
        self.probed(view, own);
        Looked::ForANetwork
    }

    /// Note who asked for the network by the Probe Request `view`: apart from the data's path.
    #[cold]
    #[inline(never)]
    fn probed<M>(&mut self, view: &Received<'_, M>, own: IndividualAddress) {
        if let BssIs::Runs(bss) = &mut self.bss
            && let Some(ApManagementRequest::Probe { peer, ssid }) =
                parse_ap_management_request(bss.facts.says.advertisement, view.bytes, own.get())
        {
            bss.looked_for(peer, ssid);
        }
    }

    /// When the next beacon of `part`, the interface, is due, or its switch: none while the radio is
    /// elsewhere.
    pub(super) fn deadline<
        'id,
        P: ReceivePort<'id>,
        Pace: RateControl,
        const AGREEMENTS: usize,
        const STAGING: usize,
        const WINDOW: usize,
    >(
        &self,
        part: &Part<'_, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
    ) -> Option<Instant> {
        let beats = match (&self.bss, &self.stop, part.radio.air) {
            (_, StopPlace::Goes(_), _) | (BssIs::Nothing, _, _) => None,
            (BssIs::Runs(bss), _, Air::Here) => bss.deadline(part.clock.is()),
            (BssIs::Runs(_), _, _) => None,
        };
        // Most of the time nobody sleeps over one.
        if part.keeps_any() {
            return beats.into_iter().chain(self.kept_until(part)).min();
        }
        beats
    }

    /// When the first of the frames that are kept for clients that sleep is over.
    #[cold]
    fn kept_until<
        'id,
        P: ReceivePort<'id>,
        Pace: RateControl,
        const AGREEMENTS: usize,
        const STAGING: usize,
        const WINDOW: usize,
    >(
        &self,
        part: &Part<'_, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
    ) -> Option<Instant> {
        let kept = self.frames.iter().filter_map(|cell| match &cell.place {
            FramePlace::Behind(_, frame)
                if cell
                    .to
                    .client()
                    .is_some_and(|client| part.given_waits(client)) =>
            {
                Some(frame.order.until)
            }
            _ => None,
        });
        kept.min()
    }

    /// Whether the radio is to listen: a BSS of ours runs, whose clients may send at any time. One that starts while the
    /// radio sleeps ends that sleep.
    pub(super) const fn waits(&self) -> bool {
        matches!(self.bss, BssIs::Runs(_))
    }

    /// Whether the radio may leave as `leaves` says.
    pub(super) fn may_leave(&self, leaves: &Leaves) -> Result<(), Stays> {
        match (&self.bss, leaves) {
            (BssIs::Runs(bss), Leaves::Bss(announced)) => bss.may_move(announced),
            (BssIs::Runs(_), Leaves::Home) | (BssIs::Nothing, Leaves::Bss(_)) => {
                Err(Stays::Unannounced)
            }
            (BssIs::Runs(_), Leaves::Station | Leaves::Widens)
            | (BssIs::Nothing, Leaves::Station | Leaves::Home | Leaves::Widens | Leaves::Sleep) => {
                Ok(())
            }
            (BssIs::Runs(_), Leaves::Sleep) => Err(Stays::Listens),
        }
    }

    /// The radio is on the channel of the interface at `now`, which it came to for whom `leaves` says:
    /// where that is for the BSS, and its next target time. A BSS that was ordered elsewhere since
    /// the radio left is on neither channel, and rests until its stop.
    pub(super) fn stands(
        &mut self,
        leaves: Option<&Leaves>,
        clock: TsfIs,
        now: Instant,
    ) -> (Air, Option<Instant>) {
        let (BssIs::Runs(bss), TsfIs::Running(zero)) = (&mut self.bss, clock) else {
            return (Air::Here, None);
        };
        if let Some(Leaves::Bss(announced)) = leaves {
            bss.moved(announced);
        }
        match bss.stands(zero, now) {
            Some(next) => (Air::Here, Some(next)),
            None => (Air::Rests, None),
        }
    }

    /// Whether a frame, or what follows it, is under way.
    fn sends(&self) -> bool {
        self.frames.iter().any(|cell| {
            matches!(
                cell.place,
                FramePlace::Behind(..) | FramePlace::Lies(..) | FramePlace::Follows(..)
            )
        })
    }

    /// Whether nothing of a frame is at `at`.
    fn is_free(&self, at: Index<GIVEN_FRAMES>) -> bool {
        matches!(at.entry(&self.frames).place, FramePlace::Free)
    }

    /// Whether every command but a stop has ended.
    fn stops_alone(&self) -> bool {
        let frames = self.frames.iter();
        frames
            .into_iter()
            .all(|cell| matches!(cell.place, FramePlace::Free))
            && matches!(self.start, Place::Free)
            && matches!(self.protection, Place::Free)
            && matches!(self.switch, Place::Free)
            && matches!(self.group_key, GroupKeyPlace::Free)
            && matches!(self.closes, Place::Free)
            && self.commands.is_empty()
            && self.queries.is_empty()
            && self.watches.is_empty()
    }

    /// The place of a pairwise key of `client` is empty again. It is of a frame that is here;
    /// `Some`: of none.
    pub(super) fn keep(
        &mut self,
        client: Client<CLIENTS>,
        room: EmptyKeyRoom,
    ) -> Option<EmptyKeyRoom> {
        let brought = self.frames.iter_mut().find(|cell| {
            cell.to == FrameTo::Client(client)
                && !matches!(cell.place, FramePlace::Free)
                && cell.rooms.pairwise.is_none()
        });
        match brought {
            Some(cell) => {
                cell.rooms.home(|rooms| rooms.and_pairwise(room));
                None
            }
            None => Some(room),
        }
    }
}

#[cfg(test)]
impl<T: AccessPointTickets, B, K, const CLIENTS: usize> AccessPointLane<'_, T, B, K, CLIENTS> {
    /// What lies in each place, for the search that merges equal states.
    pub(super) fn key(&self) -> std::string::String {
        let frames = self.frames.each_ref().map(|cell| {
            let then = |then: &Then| core::mem::discriminant(then);
            match &cell.place {
                FramePlace::Free => std::string::String::new(),
                FramePlace::Behind(_, frame) => std::format!("behind {:?}", then(&frame.then)),
                FramePlace::Lies(_, next) => std::format!("lies {:?}", then(next)),
                FramePlace::Follows(_, end, following) => std::format!("{end:?} {following:?}"),
                FramePlace::Ended(_, end) => std::format!("ended {end:?}"),
                FramePlace::Refused(_, why, _, behind) => std::format!("{why:?} {behind:?}"),
            }
        });
        let clients = self
            .clients
            .each_ref()
            .map(|client| core::mem::discriminant(&client.command));
        let queries = self
            .clients
            .each_ref()
            .map(|client| core::mem::discriminant(&client.query));
        let watches = self
            .clients
            .each_ref()
            .map(|client| core::mem::discriminant(&client.watch));
        let stop = core::mem::discriminant(&self.stop);
        let group_key = core::mem::discriminant(&self.group_key);
        let bss = match &self.bss {
            BssIs::Nothing => std::string::String::new(),
            BssIs::Runs(bss) => bss.key(),
        };
        std::format!("{frames:?} {clients:?} {queries:?} {watches:?} {stop:?} {group_key:?} {bss}")
    }
}

/// The part of the access point.
type Clients<
    'r,
    'id,
    P,
    Pace,
    const CLIENTS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> = Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>;

/// A step over the engine of a radio that has an access point.
macro_rules! step {
    ($(
        $(#[$meta:meta])*
        fn $name:ident($engine:ident, $turn:ident $(, $arg:tt: $Arg:ty)*) -> $Back:ty $body:block
    )*) => {$(
        $(#[$meta])*
        fn $name<
            'r,
            'id: 'r,
            P: EnginePort<'id, PEERS, BYTES, FRAMES>,
            S,
            T: AccessPointTickets + 'r,
            X: Surrounds<'id, P, PEERS, MSDU>,
            Pace: RateControl,
            const PEERS: usize,
            const CLIENTS: usize,
            const LENT: usize,
            const GROUPS: usize,
            const AGREEMENTS: usize,
            const MSDU: usize,
            const STAGING: usize,
            const WINDOW: usize,
            const BYTES: usize,
            const FRAMES: usize,
        >(
            $engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
            $turn: &mut Turn<'_, P, X>,
            $($arg: $Arg,)*
        ) -> $Back
        where
            S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
                + Has<Clients<'r, 'id, P, Pace, CLIENTS, AGREEMENTS, STAGING, WINDOW>>
                + Has<GroupPeer<'id, GROUPS>>
                + HasClientLane<'r, T, P::Block, P::Caps, CLIENTS>,
            P::Ack: Copy,
            P::BlockAck: Copy,
            P::Denial: Copy,
        $body
    )*};
}

/// The part of the access point among those of `$engine`.
macro_rules! clients {
    ($engine:expr) => {
        <S as Has<Clients<'r, 'id, P, Pace, CLIENTS, AGREEMENTS, STAGING, WINDOW>>>::part_mut(
            &mut $engine.parts,
        )
    };
}

/// Its data.
macro_rules! data {
    ($engine:expr) => {
        $engine.interface::<Clients<'r, 'id, P, Pace, CLIENTS, AGREEMENTS, STAGING, WINDOW>>()
    };
}

/// Ask one of the ends' questions with the types that nothing of its arguments says.
macro_rules! ends_of {
    ($name:ident($engine:expr $(, $arg:expr)*)) => {
        $name::<
            P, S, T, Pace, PEERS, CLIENTS, LENT, GROUPS, AGREEMENTS, MSDU, STAGING, WINDOW, BYTES, FRAMES,
        >($engine $(, $arg)*)
    };
}

/// Call a step with the types that nothing of its arguments says.
macro_rules! steps {
    ($name:ident($engine:expr, $turn:expr $(, $arg:expr)*)) => {
        $name::<
            P, S, T, X, Pace, PEERS, CLIENTS, LENT, GROUPS, AGREEMENTS, MSDU, STAGING,
            WINDOW, BYTES, FRAMES,
        >($engine, $turn $(, $arg)*)
    };
}

step! {
    /// Take `command` of the BSS.
    fn take_bss(engine, turn, command: BssCommand<T::Bss, P::Block, P::Caps, CLIENTS>) -> Rest {
        match command {
            BssCommand::Frame(FrameTicket { at, ticket }, to, mut frame) => {
                let mut rest = Rest::Event;
                if frame.then.rests()
                    && let Some(client) = to.client()
                    // One that waits holds its client's data as it goes.
                    && !clients!(engine).waits_for(client)
                    && let Some(mut data) = data!(engine)
                    && let PeerPlace::Linked(mut linked) = data.client(client)
                {
                    rest = linked.hold(turn);
                }
                let keys = core::mem::replace(&mut frame.before, FrameKeys::NONE);
                **at.slot(&mut engine.parts.lane().frames) = FrameCell {
                    to,
                    place: FramePlace::Behind(ticket, frame),
                    rooms: EmptyRooms::NONE,
                };
                rest = rest.and(steps!(installs(engine, turn, at, to, keys)));
                rest.and(steps!(follow(engine, turn)))
            }
            BssCommand::Start(ticket, room, keys) => {
                // The rest behind a switch was the last BSS's.
                let radio = &mut clients!(engine).radio;
                if radio.air == Air::Rests {
                    radio.air = Air::Here;
                }
                let (starts, rest) = steps!(starts(engine, turn, room, &keys));
                engine.parts.lane().start = Place::Taken((ticket, starts, keys.erased()));
                rest
            }
            BssCommand::Protection(ticket, protection) => {
                let told = match &mut engine.parts.lane().bss {
                    BssIs::Runs(bss) => {
                        bss.protection = protection;
                        Some(bss.asks())
                    }
                    BssIs::Nothing => None,
                };
                let flows = engine.data;
                let access_point = clients!(engine);
                let done = match (flows, told) {
                    (Data::Flowing, Some(told)) => {
                        access_point.plane.protects(told, turn.port);
                        Done::Done
                    }
                    (Data::Flowing | Data::Stopped | Data::Rested, _) => Done::Stopped,
                };
                engine.parts.lane().protection = Place::Taken((ticket, done));
                Rest::Event
            }
            BssCommand::Switch(ticket, switch) => {
                let (data, tsf) = (engine.data, clients!(engine).clock.is());
                let lane = engine.parts.lane();
                lane.orders = lane.orders.wrapping_add(1);
                let switch = (switch, lane.orders);
                let switches = match (&mut lane.bss, data, tsf) {
                    (BssIs::Runs(bss), Data::Flowing, TsfIs::Running(zero)) => {
                        bss.switches(switch, zero, turn.now)
                    }
                    (BssIs::Runs(_) | BssIs::Nothing, _, _) => Switches::Stopped,
                };
                engine.parts.lane().switch = Place::Taken((ticket, switches));
                Rest::Event
            }
            BssCommand::GroupKey(ticket, key_id, key) => {
                let mut rest = Rest::Event;
                let place = if let Some(mut data) = data!(engine)
                    && let GroupPlaceNow::Linked(mut group) = data.group::<GROUPS>()
                    && let GroupTxKeyPlace::Installed(before) = group.key()
                {
                    rest = before.remove();
                    GroupKeyPlace::Waits(ticket, key_id, key)
                } else {
                    GroupKeyPlace::Ended(ticket, Done::Stopped, erased_group(key))
                };
                engine.parts.lane().group_key = place;
                rest.and(steps!(follow(engine, turn)))
            }
            BssCommand::Closes(ticket) => {
                clients!(engine).keeps = Keeps::Nothing;
                engine.parts.lane().closes = Place::Taken(ticket);
                let rest = steps!(follow(engine, turn));
                // What lies among a sleeper's data goes too.
                rest.and(engine.intake(turn))
            }
            BssCommand::Stop(ticket) => {
                engine.parts.lane().stop = StopPlace::Waits(ticket);
                steps!(follow(engine, turn))
            }
        }
    }

    /// The BSS is as `facts` say, with `keys`: what became of it, and what is left to do.
    fn starts(
        engine,
        turn,
        facts: BssRoom<P::Caps>,
        keys: &BssKeys
    ) -> (Starts<P::Caps>, Rest) {
        let refused = |why, facts: BssRoom<P::Caps>| {
            let (_, room) = facts.vacate();
            (Starts::Refused(why, room), Rest::Event)
        };
        if let BssIs::Runs(_) = engine.parts.lane().bss {
            return refused(NotStarted::Runs, facts);
        }
        let sealed = match keys {
            BssKeys::Open => InterfaceProtection::Open,
            BssKeys::Ccmp128 { spp, .. } => InterfaceProtection::Ccmp128(*spp),
        };
        let access_point = clients!(engine).own;
        let Some(mut data) = data!(engine) else {
            return refused(NotStarted::Stopped, facts);
        };
        match data.rule() {
            ReceiveRule::Off(off) => off.set(&facts.rule, sealed, turn.port),
            ReceiveRule::Set(mut set) => set.change(&facts.rule, sealed, turn.port),
        }
        let mut rest = Rest::Event;
        if let GroupPlaceNow::Free(free) = data.group::<GROUPS>() {
            let link = NewGroupLink {
                access_point,
                rate: facts.group_rate,
            };
            rest = rest.and(free.link(link, turn));
        }
        if let BssKeys::Ccmp128 { key_id, key, .. } = keys
            && let GroupPlaceNow::Linked(mut group) = data.group::<GROUPS>()
            && let GroupTxKeyPlace::Empty(empty) = group.key()
        {
            rest = rest.and(empty.install((*key_id, key), turn));
        }
        let bss = Bss::new(facts);
        let access_point = clients!(engine);
        access_point.keeps = Keeps::ForSleepers;
        access_point.plane.join(bss.facts.bss);
        // Its own rates and its preamble hold from now on, whether its members ask for more or not.
        access_point.plane.protects(bss.asks(), turn.port);
        // The first beacon is due at the zero, behind everything that it stands for.
        let zero = match access_point.clock.now() {
            TsfNow::Stopped(stands) => stands.start(turn.port).zero(),
            TsfNow::Running(runs) => runs.zero(),
        };
        engine.parts.lane().bss = BssIs::Runs(bss);
        (Starts::Started(zero), rest.and(engine.intake(turn)))
    }

    /// Take a command of one client.
    fn take_client(engine, turn, command: ClientCommand<T::Client, CLIENTS>) -> Rest {
        let ClientCommand { client, ticket, word } = command;
        let mut rest = Rest::Event;
        // A link that was given before the stop is taken behind it, and nothing would end it.
        let stops = matches!(engine.parts.lane().stop, StopPlace::Goes(_));
        let data = data!(engine);
        let (place, unlinks) = match (word, data) {
            (ClientWord::Link(room), Some(mut data)) if !stops => {
                let done = match data.client(client) {
                    PeerPlace::Free(free) => {
                        rest = free.link(*room, Carrying::Held, turn);
                        Done::Done
                    }
                    // The controller waited for the end of the last link.
                    PeerPlace::Linked(_) => Done::Stopped,
                };
                (ClientPlace::Linked(ticket, done, room.vacate().1), false)
            }
            (ClientWord::Link(room), _) => {
                (ClientPlace::Linked(ticket, Done::Stopped, room.vacate().1), false)
            }
            (ClientWord::Release, Some(mut data)) => {
                let done = match data.client(client) {
                    PeerPlace::Linked(mut linked) => {
                        rest = linked.release(turn);
                        Done::Done
                    }
                    PeerPlace::Free(_) => Done::Stopped,
                };
                (ClientPlace::Released(ticket, done), false)
            }
            (ClientWord::Release, None) => {
                (ClientPlace::Released(ticket, Done::Stopped), false)
            }
            (ClientWord::Unlink, _) => (ClientPlace::Unlinks(ticket), true),
            (ClientWord::Reads, _) => {
                let group = <S as Has<GroupPeer<'id, GROUPS>>>::part(&engine.parts).last_number();
                let heard = clients!(engine).last_heard(client);
                let reads = heard.map(|heard| ClientReading { heard, group });
                (ClientPlace::Reads(ticket, reads), false)
            }
            (ClientWord::Agreement(tid, agreed), _) => {
                let whose = (client, tid);
                let agreed = (agreed, turn.now);
                clients!(engine).agreed(turn.port, turn.events, whose, agreed);
                rest = engine.intake(turn);
                (ClientPlace::Agreed(ticket), false)
            }
        };
        let lane = engine.parts.lane();
        client.index().slot(&mut lane.clients).command = place;
        lane.commands.insert(client.index());
        if unlinks {
            return steps!(unlink(engine, turn, client));
        }
        rest
    }

    /// Take the question to a client.
    fn take_query(engine, turn, command: QueryCommand<T::Query, CLIENTS>) -> Rest {
        let QueryCommand { client, ticket, word } = command;
        let QueryWord { question, how } = word;
        let lane = engine.parts.lane();
        client.index().slot(&mut lane.clients).query = Place::Taken(ticket);
        lane.queries.insert(client.index());
        if engine.data == Data::Flowing {
            clients!(engine).asks(client, question, how);
        }
        engine.intake(turn)
    }

    /// End the link of `client`, when it has one.
    fn unlink(engine, turn, client: Client<CLIENTS>) -> Rest {
        if let Some(mut data) = data!(engine)
            && let PeerPlace::Linked(peer) = data.client(client)
        {
            return peer.unlink(turn);
        }
        Rest::Event
    }

    /// Install the pairwise key of `keys`, those of the frame at `at`, once nothing of the client's
    /// is on the air, in the place of its link's when it has one. Without a link it is erased.
    fn installs(
        engine,
        turn,
        at: Index<GIVEN_FRAMES>,
        to: FrameTo<CLIENTS>,
        keys: FrameKeys
    ) -> Rest {
        let Keys { pairwise, group } = keys;
        if let Some(room) = group {
            // An access point is told no key of a group's.
            let room = erased_word(room);
            let cell = at.slot(&mut engine.parts.lane().frames);
            cell.rooms.home(|rooms| rooms.and_group(room));
        }
        let Some(room) = pairwise else {
            return Rest::Event;
        };
        // The controller waits for the end of each frame that brings a key, so none is being
        // written.
        if let Some(client) = to.client()
            && !clients!(engine).writes(client)
            && let Some(mut data) = data!(engine)
            && let PeerPlace::Linked(peer) = data.client(client)
        {
            let (rest, earlier) = match peer.into_key() {
                KeyPlace::Empty(place) => place.install(room, turn),
                KeyPlace::Installed(place) => place.renew(room, turn),
                // Asked above, and nothing was written since.
                KeyPlace::Writing(_) => (Rest::Event, None),
            };
            engine.key_home(client.peer(), earlier);
            return rest;
        }
        let room = erased(room);
        let cell = at.slot(&mut engine.parts.lane().frames);
        cell.rooms.home(|rooms| rooms.and_pairwise(room));
        Rest::Event
    }

    /// Do what the frames wait for, and what follows them, as far as it goes now; then what a stop
    /// waits for, and the group's new key.
    fn follow(engine, turn) -> Rest {
        let rest = steps!(follow_frames(engine, turn));
        match engine.parts.lane().group_key {
            GroupKeyPlace::Free | GroupKeyPlace::Ended(..) => rest,
            GroupKeyPlace::Waits(..) => rest.and(steps!(changes_key(engine, turn))),
        }
    }

    /// Install the group's new key once the one before it is gone, whose last frame is off the air then.
    /// Where the group's link ended, or the data stopped, it does not go.
    fn changes_key(engine, turn) -> Rest {
        let place = core::mem::replace(&mut engine.parts.lane().group_key, GroupKeyPlace::Free);
        let GroupKeyPlace::Waits(ticket, key_id, key) = place else {
            engine.parts.lane().group_key = place;
            return Rest::Event;
        };
        let mut rest = Rest::Event;
        let mut done = Done::Stopped;
        if let Some(mut data) = data!(engine)
            && let GroupPlaceNow::Linked(mut group) = data.group::<GROUPS>()
        {
            match group.key() {
                GroupTxKeyPlace::Empty(empty) => {
                    rest = empty.install((key_id, &key), turn);
                    done = Done::Done;
                }
                GroupTxKeyPlace::Leaving | GroupTxKeyPlace::Installed(_) => {
                    engine.parts.lane().group_key = GroupKeyPlace::Waits(ticket, key_id, key);
                    return Rest::Event;
                }
            }
        }
        engine.parts.lane().group_key = GroupKeyPlace::Ended(ticket, done, erased_group(key));
        rest
    }

    /// The same of the frames and of a stop.
    fn follow_frames(engine, turn) -> Rest {
        let mut rest = Rest::Event;
        for at in Index::every() {
            // Most of the time there is none.
            if engine.parts.lane().is_free(at) {
                continue;
            }
            rest = rest.and(steps!(follow_frame(engine, turn, at)));
        }
        #[cfg(test)]
        clients!(engine).watched_all(turn.now);
        let times = clients!(engine).times();
        let watches = engine.parts.lane().watches;
        for at in watches.and(times).each() {
            clients!(engine).watched(Client::of_index(at), turn.now);
        }
        let lane = engine.parts.lane();
        let ticket = match core::mem::replace(&mut lane.stop, StopPlace::Free) {
            StopPlace::Waits(ticket) if !lane.sends() => ticket,
            stop => {
                let goes = matches!(stop, StopPlace::Goes(_));
                lane.stop = stop;
                if goes {
                    steps!(tsf_stops(engine, turn));
                }
                return rest;
            }
        };
        lane.stop = StopPlace::Goes(ticket);
        if let Some(mut data) = data!(engine) {
            if let ReceiveRule::Set(set) = data.rule() {
                set.end(turn.port);
            }
            if let GroupPlaceNow::Linked(group) = data.group::<GROUPS>() {
                rest = rest.and(group.unlink(turn));
            }
        }
        for client in PeerOf::every() {
            rest = rest.and(steps!(unlink(engine, turn, client)));
        }
        withdraw_own::<AccessPoint, _, PEERS, _, _>(turn.port);
        clients!(engine).own_withdrawn();
        let rest = rest.and(engine.intake(turn));
        steps!(tsf_stops(engine, turn));
        rest
    }

    /// The last of an interface that stops, behind its rule and its keys: its TSF, by which its beacons
    /// went.
    fn tsf_stops(engine, turn) -> () {
        // Of stopped data the radio's stop ends it.
        if engine.data != Data::Flowing || !ends_of!(emptied(engine, turn.port)) {
            return;
        }
        if let TsfNow::Running(runs) = clients!(engine).clock.now() {
            let _: TsfStands<'_, '_> = runs.stop(turn.port);
        }
    }

    /// Do what is next for the frame at `at`.
    fn follow_frame(engine, turn, at: Index<GIVEN_FRAMES>) -> Rest {
        let mut rest = Rest::Event;
        // A frame has three steps at most: laid, ended, followed.
        loop {
            let access_point = clients!(engine);
            let sent = access_point.given.at(at.widen()).ended();
            let sent = sent.map(|(_, _, fate)| fate);
            let to = at.entry(&engine.parts.lane().frames).to;
            let access_point = clients!(engine);
            let writes = to.client().is_some_and(|client| access_point.writes(client));
            let unlinked = to.client().is_none_or(|client| access_point.unlinked(client));
            let sleeper = to.client().filter(|client| access_point.waits_for(*client));
            let cell = at.slot(&mut engine.parts.lane().frames);
            match core::mem::replace(&mut cell.place, FramePlace::Free) {
                // A management frame is bufferable (IEEE Std 802.11-2024, 11.2.2) and kept for a client that sleeps, as its
                // data is. It lies in no list of the port's meanwhile, which others share.
                FramePlace::Behind(ticket, frame)
                    if !writes
                        && frame.order.class == FrameClass::Management
                        && turn.now < frame.order.until
                        && let Some(client) = sleeper =>
                {
                    clients!(engine).is_kept(client);
                    let cell = at.slot(&mut engine.parts.lane().frames);
                    cell.place = FramePlace::Behind(ticket, frame);
                    return rest;
                }
                FramePlace::Behind(ticket, frame) if !writes => {
                    if let Some(client) = to.client() {
                        clients!(engine).is_given(client);
                        if frame.then.rests()
                            && let Some(mut data) = data!(engine)
                            && let PeerPlace::Linked(mut linked) = data.client(client)
                        {
                            rest = rest.and(linked.hold(turn));
                        }
                    }
                    let whose = (at, to.client());
                    let when = (engine.data, turn.now);
                    let laid = clients!(engine).lay_given(turn.port, frame, whose, when);
                    let cell = at.slot(&mut engine.parts.lane().frames);
                    match laid {
                        Ok(then) => cell.place = FramePlace::Lies(ticket, then),
                        Err((why, block, Then::Unlink)) => {
                            cell.place = FramePlace::Refused(ticket, why, block, Behind::Unlink);
                            if let Some(client) = to.client() {
                                rest = rest.and(steps!(unlink(engine, turn, client)));
                            }
                            return rest;
                        }
                        Err((why, block, then)) => {
                            cell.rooms.of(then);
                            cell.place = FramePlace::Refused(ticket, why, block, Behind::Nothing);
                        }
                    }
                    return rest.and(engine.intake(turn));
                }
                FramePlace::Lies(ticket, then) if let Some(fate) = sent => {
                    let end = FrameEnd::from(fate);
                    match (then, to.client()) {
                        (Then::Keys(keys), Some(_)) if end == FrameEnd::Delivered => {
                            cell.place = FramePlace::Follows(ticket, end, Following::Key);
                            rest = rest.and(steps!(installs(engine, turn, at, to, keys)));
                        }
                        (Then::Unlink, Some(client)) => {
                            cell.place = FramePlace::Follows(ticket, end, Following::Unlink);
                            rest = rest.and(steps!(unlink(engine, turn, client)));
                        }
                        (Then::Release, Some(client)) if end == FrameEnd::Delivered => {
                            cell.place = FramePlace::Ended(ticket, end);
                            if let Some(mut data) = data!(engine)
                                && let PeerPlace::Linked(mut peer) = data.client(client)
                            {
                                rest = rest.and(peer.release(turn));
                            }
                        }
                        (then, _) => {
                            cell.rooms.of(then);
                            cell.place = FramePlace::Ended(ticket, end);
                        }
                    }
                }
                FramePlace::Follows(ticket, end, following)
                    if match following {
                        Following::Key => !writes,
                        Following::Unlink => unlinked,
                    } =>
                {
                    cell.place = FramePlace::Ended(ticket, end);
                }
                place => {
                    cell.place = place;
                    return rest;
                }
            }
        }
    }
}

/// What the ends of an access point's commands are read from, with a port alone.
macro_rules! ends {
    ($(
        $(#[$meta:meta])*
        fn $name:ident($engine:ident $(, $arg:tt: $Arg:ty)*) -> $Back:ty $body:block
    )*) => {$(
        $(#[$meta])*
        fn $name<
            'r,
            'id: 'r,
            P: EnginePort<'id, PEERS, BYTES, FRAMES>,
            S,
            T: AccessPointTickets + 'r,
            Pace: RateControl,
            const PEERS: usize,
            const CLIENTS: usize,
            const LENT: usize,
            const GROUPS: usize,
            const AGREEMENTS: usize,
            const MSDU: usize,
            const STAGING: usize,
            const WINDOW: usize,
            const BYTES: usize,
            const FRAMES: usize,
        >(
            $engine: &mut Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>,
            $($arg: $Arg,)*
        ) -> $Back
        where
            S: Has<Clients<'r, 'id, P, Pace, CLIENTS, AGREEMENTS, STAGING, WINDOW>>
                + Has<GroupPeer<'id, GROUPS>>
                + HasClientLane<'r, T, P::Block, P::Caps, CLIENTS>,
        $body
    )*};
}

ends! {
    /// Watch the TIDs of a client.
    fn take_watch(engine, command: WatchCommand<T::Watch, CLIENTS>) -> () {
        let WatchCommand { client, ticket, word: WatchWord { of } } = command;
        clients!(engine).watch(client, of);
        let lane = engine.parts.lane();
        client.index().slot(&mut lane.clients).watch = Place::Taken(ticket);
        lane.watches.insert(client.index());
    }

    /// The next command of a client that ended.
    fn client_end(engine) -> Option<ClientEnd<T::Client, CLIENTS>> {
        for at in engine.parts.lane().commands.each() {
            let client = Client::of_index(at);
            let unlinked = clients!(engine).unlinked(client);
            let lane = engine.parts.lane();
            let place = &mut client.index().slot(&mut lane.clients).command;
            let (ticket, word) = match core::mem::replace(place, ClientPlace::Free) {
                ClientPlace::Free => continue,
                ClientPlace::Linked(ticket, done, room) => {
                    (ticket, ClientEndWord::Linked(done, room))
                }
                ClientPlace::Released(ticket, done) => (ticket, ClientEndWord::Released(done)),
                ClientPlace::Reads(ticket, reads) => (ticket, ClientEndWord::Reads(reads)),
                ClientPlace::Agreed(ticket) => (ticket, ClientEndWord::Agreed),
                ClientPlace::Unlinks(ticket) if unlinked => {
                    (ticket, ClientEndWord::Unlinked)
                }
                yet @ ClientPlace::Unlinks(_) => {
                    *place = yet;
                    continue;
                }
            };
            lane.commands.remove(at);
            return Some(ClientEnd { client, ticket, word });
        }
        None
    }

    /// The next question to a client that ended.
    fn query_end(engine) -> Option<QueryEnd<T::Query, CLIENTS>> {
        for at in engine.parts.lane().queries.each() {
            let client = Client::of_index(at);
            let data = engine.data;
            let Some(end) = clients!(engine).question_end(client, data) else {
                continue;
            };
            let lane = engine.parts.lane();
            lane.queries.remove(at);
            let place = &mut client.index().slot(&mut lane.clients).query;
            if let Some(ticket) = place.give() {
                clients!(engine).query_is(client, Query::Nothing);
                return Some(QueryEnd { client, ticket, end });
            }
        }
        None
    }

    /// The next watch of a client that ended.
    fn watch_end(engine) -> Option<WatchEnd<T::Watch, CLIENTS>> {
        for at in engine.parts.lane().watches.each() {
            let client = Client::of_index(at);
            let data = engine.data;
            let Some(what) = clients!(engine).says_watched(client, data) else {
                continue;
            };
            let lane = engine.parts.lane();
            lane.watches.remove(at);
            if let Some(ticket) = client.index().slot(&mut lane.clients).watch.give() {
                return Some(WatchEnd { client, ticket, what });
            }
        }
        None
    }

    /// Whether the interface has no link, no key and nothing on the air: neither its clients nor its
    /// group.
    fn emptied(engine, port: &mut P) -> bool {
        let access_point = clients!(engine);
        let quiet = |peer| on_air(port, AccessPoint::ROLE, peer) == OnAir::Nothing;
        let empty = Client::<CLIENTS>::every()
            .all(|client| access_point.unlinked(client) && quiet(client.peer::<PEERS>()));
        let of_the_group = <S as Has<GroupPeer<'id, GROUPS>>>::part(&engine.parts);
        empty
            && of_the_group.link_of().is_none()
            && of_the_group.key_is() == GroupKeyIs::Empty
            && quiet(group())
    }

    /// The next command of the BSS that ended.
    fn bss_end(engine, port: &mut P) -> Option<BssEnd<T::Bss, P::Block, P::Caps>> {
        let lane = engine.parts.lane();
        if let Some((ticket, starts, key)) = lane.start.give() {
            return Some(BssEnd::Started(ticket, starts, key));
        }
        if let Some((ticket, done)) = lane.protection.give() {
            return Some(BssEnd::Protected(ticket, done));
        }
        if let Some((ticket, switches)) = lane.switch.give() {
            return Some(BssEnd::Switches(ticket, switches));
        }
        if let GroupKeyPlace::Ended(..) = lane.group_key
            && let Some((ticket, done, room)) =
                core::mem::replace(&mut lane.group_key, GroupKeyPlace::Free).leaves()
        {
            return Some(BssEnd::GroupKeyed(ticket, done, room));
        }
        if let Some(ticket) = lane.closes.give() {
            return Some(BssEnd::Closes(ticket));
        }
        for at in Index::every() {
            if engine.parts.lane().is_free(at) {
                continue;
            }
            let to = at.entry(&engine.parts.lane().frames).to;
            let access_point = clients!(engine);
            let unlinked = to.client().is_none_or(|client| access_point.unlinked(client));
            let cell = at.slot(&mut engine.parts.lane().frames);
            let (ticket, end, block) = match core::mem::replace(&mut cell.place, FramePlace::Free) {
                FramePlace::Free => continue,
                FramePlace::Refused(ticket, why, block, behind)
                    if behind == Behind::Nothing || unlinked =>
                {
                    (ticket, FrameEnd::NotSent(why), block)
                }
                FramePlace::Ended(ticket, end) => match port.lend_block() {
                    Ok(block) => (ticket, end, block),
                    // Without a block free, behind a later section ([`FramePlace::Ended`]).
                    Err(_) => {
                        cell.place = FramePlace::Ended(ticket, end);
                        continue;
                    }
                },
                yet => {
                    cell.place = yet;
                    continue;
                }
            };
            let rooms = core::mem::replace(&mut cell.rooms, EmptyRooms::NONE);
            clients!(engine).given.at_mut(at.widen()).read();
            return Some(BssEnd::Frame(FrameTicket { at, ticket }, end, block, rooms));
        }
        // The last of the ends: nothing else is under way.
        // Only a stop asks whether the table is empty, which goes over it.
        if !matches!(engine.parts.lane().stop, StopPlace::Goes(_)) {
            return None;
        }
        let empty = ends_of!(emptied(engine, port)) && clients!(engine).clock.is() == TsfIs::Stopped;
        let lane = engine.parts.lane();
        match core::mem::replace(&mut lane.stop, StopPlace::Free) {
            StopPlace::Goes(ticket) if empty && lane.stops_alone() => {
                let bss = core::mem::replace(&mut lane.bss, BssIs::Nothing);
                let room = match bss {
                    BssIs::Runs(bss) => Some(bss.facts.vacate().1),
                    BssIs::Nothing => None,
                };
                Some(BssEnd::Stopped(ticket, room))
            }
            stop => {
                lane.stop = stop;
                None
            }
        }
    }
}

/// The end of a command of any of an access point's lanes, at its engine's end.
pub enum AccessPointEnd<T: AccessPointTickets, K: 'static, const CLIENTS: usize> {
    Bss(BssEnd<T::Bss, (), K>),
    Client(ClientEnd<T::Client, CLIENTS>),
    Query(QueryEnd<T::Query, CLIENTS>),
    Watch(WatchEnd<T::Watch, CLIENTS>),
}

/// The end of every command of the access point that was not asked for, given to `end` behind the
/// installation's retirement ([`Engine::ends`]). The room of a BSS that ran and that no stop was
/// asked for comes back.
pub(super) fn bss_ends<
    'r,
    'id: 'r,
    P: ReceivePort<'id>,
    T: AccessPointTickets,
    B,
    Pace: RateControl,
    const CLIENTS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
>(
    access_point: &Clients<'r, 'id, P, Pace, CLIENTS, AGREEMENTS, STAGING, WINDOW>,
    lane: &mut AccessPointLane<'r, T, B, P::Caps, CLIENTS>,
    end: &mut impl FnMut(AccessPointEnd<T, P::Caps, CLIENTS>),
) -> Option<EmptyBssRoom<P::Caps>> {
    for client in Client::<CLIENTS>::every() {
        let cell = client.index().slot(&mut lane.clients);
        let command = match core::mem::replace(&mut cell.command, ClientPlace::Free) {
            ClientPlace::Free => None,
            ClientPlace::Linked(ticket, done, room) => {
                Some((ticket, ClientEndWord::Linked(done, room)))
            }
            ClientPlace::Released(ticket, done) => Some((ticket, ClientEndWord::Released(done))),
            ClientPlace::Reads(ticket, reads) => Some((ticket, ClientEndWord::Reads(reads))),
            ClientPlace::Agreed(ticket) => Some((ticket, ClientEndWord::Agreed)),
            ClientPlace::Unlinks(ticket) => Some((ticket, ClientEndWord::Unlinked)),
        };
        if let Some((ticket, word)) = command {
            end(AccessPointEnd::Client(ClientEnd {
                client,
                ticket,
                word,
            }));
        }
        if let Some(ticket) = cell.query.give() {
            let came = match access_point.query(client) {
                Query::Ended(fate) => fate.into(),
                Query::Nothing | Query::Waits(..) | Query::Written(..) => {
                    FrameEnd::NotSent(Unsent::Stopped)
                }
            };
            end(AccessPointEnd::Query(QueryEnd {
                client,
                ticket,
                end: came,
            }));
        }
        if let Some(ticket) = cell.watch.give() {
            end(AccessPointEnd::Watch(WatchEnd {
                client,
                ticket,
                what: Watched::Over,
            }));
        }
    }
    (lane.commands, lane.queries) = (PeerSet::EMPTY, PeerSet::EMPTY);
    lane.watches = PeerSet::EMPTY;
    for at in Index::every() {
        let sent = access_point.given.at(at.widen()).ended();
        let cell = at.slot(&mut lane.frames);
        let frame = core::mem::replace(&mut cell.place, FramePlace::Free);
        if let Some((ticket, came)) = frame.leaves(sent.map(|(_, _, fate)| fate), &mut cell.rooms) {
            let rooms = core::mem::replace(&mut cell.rooms, EmptyRooms::NONE);
            let ticket = FrameTicket { at, ticket };
            end(AccessPointEnd::Bss(BssEnd::Frame(ticket, came, (), rooms)));
        }
    }
    if let Some((ticket, starts, key)) = lane.start.give() {
        end(AccessPointEnd::Bss(BssEnd::Started(ticket, starts, key)));
    }
    if let Some((ticket, done)) = lane.protection.give() {
        end(AccessPointEnd::Bss(BssEnd::Protected(ticket, done)));
    }
    if let Some((ticket, switches)) = lane.switch.give() {
        end(AccessPointEnd::Bss(BssEnd::Switches(ticket, switches)));
    }
    let key = core::mem::replace(&mut lane.group_key, GroupKeyPlace::Free);
    if let Some((ticket, done, room)) = key.leaves() {
        end(AccessPointEnd::Bss(BssEnd::GroupKeyed(ticket, done, room)));
    }
    if let Some(ticket) = lane.closes.give() {
        end(AccessPointEnd::Bss(BssEnd::Closes(ticket)));
    }
    let room = match core::mem::replace(&mut lane.bss, BssIs::Nothing) {
        BssIs::Runs(bss) => Some(bss.facts.vacate().1),
        BssIs::Nothing => None,
    };
    // The last, as in a run, and it brings the room of the BSS.
    match lane.stop.give() {
        Some(ticket) => {
            end(AccessPointEnd::Bss(BssEnd::Stopped(ticket, room)));
            None
        }
        None => room,
    }
}

/// The engine of a radio that has an access point, as its controller commands it.
pub trait AccessPointCommanded<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: AccessPointTickets,
    const PEERS: usize,
    const CLIENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
>
{
    /// Take `command` of the BSS.
    fn bss<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        command: BssCommand<T::Bss, P::Block, P::Caps, CLIENTS>,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest;

    /// Take `command` of a client.
    fn client<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        command: ClientCommand<T::Client, CLIENTS>,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest;

    /// Take the question to a client.
    fn query<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        command: QueryCommand<T::Query, CLIENTS>,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest;

    /// Take the watch of a client.
    fn watch(&mut self, command: WatchCommand<T::Watch, CLIENTS>);

    /// Do what follows the frames that ended, what a frame waits for that a key goes before, and
    /// what a stop waits for. A pump asks behind each section, before the ends: what is left to do.
    fn clients_follow<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest;

    /// The next command of a client that ended. A pump asks behind each section, until there is
    /// none, before [`Self::bss_ended`].
    fn client_ended(&mut self) -> Option<ClientEnd<T::Client, CLIENTS>>;

    /// The same of the questions.
    fn query_ended(&mut self) -> Option<QueryEnd<T::Query, CLIENTS>>;

    /// The same of the watches.
    fn watch_ended(&mut self) -> Option<WatchEnd<T::Watch, CLIENTS>>;

    /// The same of the BSS's commands.
    fn bss_ended(&mut self, port: &mut P) -> Option<BssEnd<T::Bss, P::Block, P::Caps>>;
}

/// The commands of an access point, taken and given by its engine, whichever other interface it
/// has.
macro_rules! commanded {
    ($T:ident) => {
        fn bss<X: Surrounds<'id, P, PEERS, MSDU>>(
            &mut self,
            command: BssCommand<<$T as AccessPointTickets>::Bss, P::Block, P::Caps, CLIENTS>,
            turn: &mut Turn<'_, P, X>,
        ) -> Rest {
            take_bss::<
                P,
                _,
                $T,
                X,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self, turn, command)
        }

        fn client<X: Surrounds<'id, P, PEERS, MSDU>>(
            &mut self,
            command: ClientCommand<<$T as AccessPointTickets>::Client, CLIENTS>,
            turn: &mut Turn<'_, P, X>,
        ) -> Rest {
            take_client::<
                P,
                _,
                $T,
                X,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self, turn, command)
        }

        fn query<X: Surrounds<'id, P, PEERS, MSDU>>(
            &mut self,
            command: QueryCommand<<$T as AccessPointTickets>::Query, CLIENTS>,
            turn: &mut Turn<'_, P, X>,
        ) -> Rest {
            take_query::<
                P,
                _,
                $T,
                X,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self, turn, command)
        }

        fn watch(&mut self, command: WatchCommand<<$T as AccessPointTickets>::Watch, CLIENTS>) {
            take_watch::<
                P,
                _,
                $T,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self, command);
        }

        fn clients_follow<X: Surrounds<'id, P, PEERS, MSDU>>(
            &mut self,
            turn: &mut Turn<'_, P, X>,
        ) -> Rest {
            follow::<
                P,
                _,
                $T,
                X,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self, turn)
        }

        fn client_ended(
            &mut self,
        ) -> Option<ClientEnd<<$T as AccessPointTickets>::Client, CLIENTS>> {
            client_end::<
                P,
                _,
                $T,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self)
        }

        fn query_ended(&mut self) -> Option<QueryEnd<<$T as AccessPointTickets>::Query, CLIENTS>> {
            query_end::<
                P,
                _,
                $T,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self)
        }

        fn watch_ended(&mut self) -> Option<WatchEnd<<$T as AccessPointTickets>::Watch, CLIENTS>> {
            watch_end::<
                P,
                _,
                $T,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self)
        }

        fn bss_ended(
            &mut self,
            port: &mut P,
        ) -> Option<BssEnd<<$T as AccessPointTickets>::Bss, P::Block, P::Caps>> {
            bss_end::<
                P,
                _,
                $T,
                _,
                PEERS,
                CLIENTS,
                LENT,
                GROUPS,
                AGREEMENTS,
                MSDU,
                STAGING,
                WINDOW,
                BYTES,
                FRAMES,
            >(self, port)
        }
    };
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: AccessPointTickets,
    Pace: RateControl,
    const PEERS: usize,
    const CLIENTS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> AccessPointCommanded<'id, P, T, PEERS, CLIENTS, MSDU, BYTES, FRAMES>
    for Engine<
        'r,
        'id,
        P,
        AccessPointParts<'r, 'id, P, Pace, CLIENTS, GROUPS, AGREEMENTS, STAGING, WINDOW, T>,
        PEERS,
        LENT,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
    >
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    commanded!(T);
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
> AccessPointCommanded<'id, P, A, PEERS, CLIENTS, MSDU, BYTES, FRAMES>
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
    commanded!(A);
}
