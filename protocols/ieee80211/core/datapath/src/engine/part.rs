//! A part of the engine: one interface, with all that has its role. Its peers and their links,
//! the BSS its chains contend by, its keys, groups, receive agreements and rule.
//!
//! [`Parts`] is what the radio asks of its parts, and nothing else crosses. A view of a part
//! ([`FlowingData`](super::FlowingData) and what it lends) reaches the part itself.

use oer_portable_time_values::NonZeroDuration;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AckSnr, BlockAckSnr, Channel, Ieee80211Capabilities as _, RuleIs, SoundingReport, ValueCommand,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::{AloneLeft, RateControl};

use super::access_point::{AccessPointLane, AccessPointTickets, BssIs, Looked};
use super::beacons::Beat;
use super::group::{GROUP_CATEGORY, GROUP_TID, GroupKeyIs, GroupPeer, Sleeper, WindowIs};
use super::keys::{EmptyKeyRoom, KeyAir, KeyRoom, Keyed, PeerKey};
use super::radio::{Air, FrameGoes, Leaves, LiesFor, Radio, Stay, Stays};
use super::rates::{Minted, width_on};
use super::receive::{Links, Receive, Section, both};
use super::room::{RoomOf, Roomed};
use super::senders::{At, OwnAddresses, Senders};
use super::station::{FrameEnd, StationLane, StopPlace, Unsent, Watched};
use super::{
    Agreements, AgreementsRoom, BackoffSource, Beaten, BufferedTraffic, Carriage, Carrying,
    DataEvent, DataPlane, EnginePort, EngineTx, EventSink, FrontLength, Goes, GroupKey, GroupPlace,
    Instant, InterfacePolicy, InterfaceRights, Kept, KeyIs, KeyWritten, LastHeard, Letter,
    LinkProtection, NotRenumbered, OwnFrames, OwnTurn, Peer, PolicyOf, Query, Question, QueueId,
    RX_BLOCK_ACK_WINDOW, Receives, Retrieval, RulePlace, RxBlockAckRoom, RxBlockAckStorage,
    Silence, Sleep, Told, VifRole, Watch, WhoWaits, WmmUserPriority, either, here, more_than,
    withdraw_own, withdraw_queue,
};
use super::{NamedBss, Readers};
use crate::names::{self, Client, Member, PeerOf, QueueOf, Whose};
use crate::numbers::Hold;
use crate::own::{
    self, BEACON_LINE, Came, Commanding, Fate, GivenLines, Going, LINES, Lane, Line, Lying, Manner,
    Names, Owed, OwnEnded, OwnId, OwnKind, PeerAt,
};
use crate::plane::{
    Form, Given, Linked, NotTaken, Order, PeerLink, PlaneRoom, Publishing, RateLesson, Seals,
    Starting,
};
use crate::queues::{AirTime, OwnList, QueueSet, TxList, TxQueues};
use crate::record::{
    Attempt, Ended, Frame, GivenUp, Holds, LinkSerial, Miss, OwnReads, PacketNumberOf, Settled,
    Settling, What, settle_one, whole,
};
use core::mem::MaybeUninit;
use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress, TwoAddresses};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, Behind, DataPlanePort, GroupSlot, HardwareIs, ManagementTxPlan, OnChannel,
    OpenGate, PairwiseSlot, PortBase, Prepared, QueueNow, ReceivePort, SentOf, Single, Station,
    Stopped, TxContender, TxTypes, UnitHandle,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{AgreementAsk, RxLane};
use oer_protocols_ieee80211_core_upper_mac::peers::{Found, PeerSet, PeerTable};
use oer_protocols_ieee80211_wire::beacon::ApWaiting;
use oer_protocols_ieee80211_wire::ccmp::CcmpKeyId;
use oer_protocols_ieee80211_wire::frame::{FrameProtection, set_more_data};
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmAccessCategory};
use oer_protocols_ieee80211_wire::station_power_save::StaPowerManagement;

/// One interface of role `I` on the port `P`: `COUNT` peers, each with a pairwise key's place,
/// `GROUPS` group key slots, `AGREEMENTS` receive agreements and the receive window `WINDOW`
/// (16 unless the composition names another, from 1 to the port's `rx_block_ack_max_window`;
/// the reorder holds a window of frames, `WINDOW < STAGING`).
///
/// Its places are built once for the installation's life: they stay while the data flows and
/// while it is stopped, and rest at each radio's stop.
pub struct Part<
    'r,
    'id,
    P: ReceivePort<'id>,
    I: Commanding,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> {
    /// Its own address, which changes while the radio is stopped alone, all the
    /// installation's together ([`Parts::addresses`]).
    pub(super) own: IndividualAddress,
    /// What the rate controller of each peer is made with.
    pub(super) rates: Pace::Config,
    /// The data plane: the BSS and each peer, with all that its link is.
    pub(super) plane: DataPlane<'r, P::Caps, Kept<Pace>, I, COUNT>,
    /// The peers' pairwise key places, each with the write that waits for its
    /// peer's air; at each peer whose place changed a pass looks ([`PeerTable`]).
    pub(super) keys: PeerTable<[Occupied<'r, PeerKey<'id, I>>; COUNT], COUNT>,
    /// The peers of whose key a write waits, or did: [`Self::next_key`] puts one in, and
    /// [`Self::write_key`] takes it out. A pass asks them alone.
    writes: PeerSet<COUNT>,
    /// The group key places: a station's hold the keys it receives group
    /// frames with, at most one of a key ID. An access point receives none from its group,
    /// and has none here: its slots are the group's own ([`GroupPeer`]).
    pub(super) groups: [Occupied<'r, GroupPlace<'id, I, GroupKey>>; GROUPS],
    /// The peers' receive agreements and the reorder.
    pub(super) agreements:
        Agreements<'r, 'id, I, P::Caps, P::Held, COUNT, AGREEMENTS, STAGING, WINDOW>,
    /// The interface's receive rule's place, which its controller sets
    /// ([`FlowingData::rule`](super::FlowingData::rule)).
    pub(super) rule: RulePlace<'id, I>,
    /// Where the radio is for this interface.
    pub(super) radio: Radio,
    /// The BSS that a station's rule names.
    pub(super) names_bss: Option<NamedBss>,
    /// The place of its own TSF, when it has one.
    pub(super) clock: I::Clock<'id>,
    /// Whom the last frame that it wrote itself was for.
    served: PeerOf<I, COUNT>,
    /// The names of the frames of its lines.
    pub(super) names: Names,
    /// The frame that it wrote itself.
    pub(super) written: Line,
    /// The frames that its controller gave it.
    pub(super) given: I::Given,
    /// What its controller has it tell its first peer, a station's one, of its sleep.
    pub(super) says: Says,
    /// Whether a controller's frame is kept for a client that sleeps.
    pub(super) keeps: Keeps,
}

/// Whether a controller's frame is kept for a client that sleeps (IEEE Std 802.11-2024, 11.2.3.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Keeps {
    ForSleepers,
    /// The network closes ([`BssCommand::Closes`](super::BssCommand::Closes)).
    Nothing,
}

/// The places of a [`Part`]'s tables.
pub struct PartRoom<
    'r,
    'id,
    P: ReceivePort<'id>,
    I: Commanding,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> {
    part: MaybeUninit<Part<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    peers: PlaneRoom<Kept<Pace>, COUNT>,
    keys: [MaybeUninit<PeerKey<'id, I>>; COUNT],
    groups: [MaybeUninit<GroupPlace<'id, I, GroupKey>>; GROUPS],
    agreements: AgreementsRoom<'id, I, P::Caps, P::Held, COUNT, AGREEMENTS, STAGING, WINDOW>,
}

impl<
    'r,
    'id,
    P: ReceivePort<'id>,
    I: Commanding,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Roomed for Part<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
{
    type Room = PartRoom<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>;
    const EMPTY: Self::Room = PartRoom {
        part: MaybeUninit::uninit(),
        peers: PlaneRoom::EMPTY,
        keys: [const { MaybeUninit::uninit() }; COUNT],
        groups: [const { MaybeUninit::uninit() }; GROUPS],
        agreements: RxBlockAckRoom::EMPTY,
    };
}

/// Where the word that the station sleeps, or does not, stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Says {
    Nothing,
    /// It is to be written, and goes so.
    Yet(StaPowerManagement, SaysHow),
    /// It was written, and lies in the port.
    Written,
    /// It came to this, and its controller has not read it.
    Ended(Fate),
}

/// How a Null goes, and until when.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaysHow {
    pub plan: ManagementTxPlan,
    pub until: Instant,
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id>,
    I: Commanding,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Part<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
{
    /// How our reports of the soundings of `peer` go now, by its controller; none of an access
    /// point's, which nobody sounds, nor over a set without HE, whose image has nothing of this.
    pub(super) fn sounding_report(&self, peer: PeerOf<I, COUNT>) -> Option<SoundingReport> {
        if const { P::Caps::CAPS.formats.he.is_empty() || !matches!(I::ROLE, VifRole::Station) } {
            return None;
        }
        self.plane.linked(peer)?.kept.rates.report()
    }

    /// The part of its interface's `rights`, at rest, at `own`, its tables made in `room`.
    // Of its own, so that the frames of an engine's making do not add up in one.
    #[inline(never)]
    pub(super) fn new(
        room: &'r mut RoomOf<Self>,
        own: IndividualAddress,
        interface: PolicyOf<P::Caps, Pace>,
        rights: InterfaceRights<'id, I, COUNT, GROUPS, AGREEMENTS>,
        gap: NonZeroDuration,
    ) -> Occupied<'r, Self> {
        let InterfacePolicy {
            bss,
            rts,
            agreements: share,
            rates,
        } = interface;
        let InterfaceRights {
            pairwise,
            groups,
            agreements,
            receive: rule,
            tsf,
        } = rights;
        let PartRoom {
            part,
            peers,
            keys,
            groups: group_places,
            agreements: banks,
        } = room;
        Occupied::fill(
            part,
            Self {
                own,
                rates,
                plane: DataPlane::new(peers, bss, rts),
                keys: PeerTable::new(PairwiseSlot::onto(
                    pairwise,
                    keys.each_mut(),
                    |place, slot| Occupied::fill(place, PeerKey::new(slot)),
                )),
                writes: PeerSet::EMPTY,
                groups: GroupSlot::onto(groups, group_places.each_mut(), |place, slot| {
                    Occupied::fill(place, GroupPlace::new(slot))
                }),
                agreements: RxBlockAckStorage::new(banks, agreements, gap, share),
                rule: RulePlace::new(rule),
                radio: Radio::HOME,
                names_bss: None,
                clock: I::Clock::from(tsf),
                served: PeerOf::of_index(Index::residue(0)),
                names: Names::NONE,
                written: Line::EMPTY,
                given: I::Given::EMPTY,
                says: Says::Nothing,
                keeps: Keeps::ForSleepers,
            },
        )
    }

    /// The part's state, for the search that merges equal states.
    #[cfg(test)]
    pub(super) fn key(&self) -> std::string::String {
        std::format!(
            "{:?} {} {:?} {:?}|{:?} {:?}|{}",
            self.radio.air,
            self.written.key(),
            self.given
                .lines()
                .iter()
                .map(Line::key)
                .collect::<std::vec::Vec<_>>(),
            self.says,
            Index::every()
                .map(|at| self.keys.place(at).describe())
                .collect::<std::vec::Vec<_>>(),
            self.groups
                .iter()
                .map(|group| group.live().map(GroupKey::key))
                .collect::<std::vec::Vec<_>>(),
            self.plane.key(Kept::key)
        )
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> HasClientLane<'r, T, P::Block, P::Caps, CLIENTS>
    for AccessPointParts<'r, 'id, P, Pace, CLIENTS, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
{
    fn lane(&mut self) -> &mut AccessPointLane<'r, T, P::Block, P::Caps, CLIENTS> {
        &mut self.2
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    A: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> HasClientLane<'r, A, P::Block, P::Caps, CLIENTS>
    for Both<
        'r,
        'id,
        P,
        Pace,
        CLIENTS,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
        STAGING,
        WINDOW,
        T,
        A,
    >
{
    fn lane(&mut self) -> &mut AccessPointLane<'r, A, P::Block, P::Caps, CLIENTS> {
        &mut self.4
    }
}

/// The engine's data, of every interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Data {
    /// It flows, of the interface at its own address.
    Flowing,
    /// It is stopped: nothing is laid or published, and what the run
    /// wrote stays until the radio's stop.
    Stopped,
    /// Its places rest, as before the first run.
    Rested,
}

/// A part, as a view of it is typed: how it names its peers.
pub trait Interface {
    type Peer: Copy;
}

/// What the chains' starts of a pass ask for beside their rates.
pub struct Turns<'a, D> {
    pub now: Instant,
    pub draws: &'a mut D,
}

/// The parts of a radio that have the part `M`.
pub trait Has<M> {
    fn part(&self) -> &M;
    fn part_mut(&mut self) -> &mut M;
}

/// The parts of a radio that have the places of a station's commands.
pub(super) trait HasLane<T, B, K: 'static> {
    fn lane(&mut self) -> &mut StationLane<T, B, K>;
}

/// The parts of a radio that have the places of an access point's commands.
pub(super) trait HasClientLane<'r, T: AccessPointTickets, B, K: 'static, const CLIENTS: usize> {
    fn lane(&mut self) -> &mut AccessPointLane<'r, T, B, K, CLIENTS>;
}

/// The own addresses of a radio's station and access point, two different ones: a frame to
/// one of them is that interface's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BothAddresses {
    station: IndividualAddress,
    access_point: IndividualAddress,
}

impl BothAddresses {
    pub(super) const fn station(self) -> IndividualAddress {
        self.station
    }

    pub(super) const fn access_point(self) -> IndividualAddress {
        self.access_point
    }

    /// Those that differ by their making: the station's is the first.
    pub const fn of(two: TwoAddresses) -> Self {
        Self {
            station: two.first(),
            access_point: two.local(),
        }
    }

    /// The two; `None` when they are one.
    pub fn new(station: IndividualAddress, access_point: IndividualAddress) -> Option<Self> {
        (station != access_point).then_some(Self {
            station,
            access_point,
        })
    }
}

/// What the radio asks of its parts, a tuple of them. A question of one peer or queue is
/// answered by the part it is of ([`Self::whose`]).
///
/// The types of its receive half are the engine's own: a round, and what it hands over.
pub trait Parts<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
>
{
    /// The buffers that no loan takes: one an interface, for what it writes itself.
    const OWN_BLOCKS: usize;

    /// The most units that the receive agreements of all its interfaces retain together: one receive window, as one
    /// agreement alone may. A port's places are that many, those that the network and the controllers are lent, and
    /// one through which the ring is read, so no hole takes what is theirs.
    const MOST_RETAINED: usize;

    /// Whose a peer of the radio is, and its name there.
    type Whose;

    /// Whose `peer` is.
    fn whose(peer: Peer<PEERS>) -> Self::Whose;

    /// The own addresses of the installation's interfaces, one value.
    type Addresses;

    /// They are `addresses` from now on.
    fn addresses(&mut self, addresses: Self::Addresses);

    /// What of `peer`'s data goes now.
    fn goes(&self, peer: Peer<PEERS>) -> Goes;

    /// Put the queues behind whose data a controller has a frame that goes, whether that data does, into `into`, which
    /// seldom has one.
    fn gives(&self, into: &mut QueueSet<PEERS>);

    /// The same of a frame that waits, for whatever it does.
    fn given(&self, into: &mut QueueSet<PEERS>);

    /// Whether a reply of a receive agreement or our SA Query Request waits for `peer`, owed or laid
    /// and not on the air.
    fn reply_waits(&self, peer: Peer<PEERS>) -> BufferedTraffic;

    /// A chain of `category`'s data went: what the interfaces wrote and missed there has its turn
    /// again.
    fn data_went(&mut self, category: WmmAccessCategory);

    /// Do what is due of the access point's beacons at `now`.
    fn beat(&mut self, _port: &mut P, _queues: &TxQueues<PEERS>, _now: Instant) -> Beaten {
        Beaten::AsBefore
    }

    /// The peers whose data rests while a beacon of the access point goes at `now`, its clients and the group: they wait
    /// for its end.
    fn rest_behind(&self, _now: Instant) -> PeerSet<PEERS> {
        PeerSet::EMPTY
    }

    /// The poll of `peer`, which sleeps, is `next`.
    fn poll_is(&mut self, peer: Peer<PEERS>, next: Retrieval);

    /// Whether the radio may leave so: a BSS that runs goes with its own announcement alone.
    ///
    /// # Errors
    ///
    /// Why it does not ([`Stays`]).
    fn may_leave(&self, _leaves: &Leaves) -> Result<(), Stays> {
        Ok(())
    }

    /// Whether somebody waits for the air: the station's data, in the network's storage or in the port, something of its
    /// controller's, or a BSS of ours that runs.
    fn waits(&self, port: &P, queues: &TxQueues<PEERS>) -> WhoWaits;

    /// A chain of `peer`'s data had its end at `now`.
    fn data_ended(&mut self, peer: Peer<PEERS>, now: Instant);

    /// The gate opens where it was shut: behind a sleep, or where nothing came of a move.
    fn stayed(&mut self) {}

    /// The radio is for whom `leaves` says, in `stay`, at `now`; `None`: for everybody, on the
    /// channel that it left. The next target time of a BSS that has it.
    fn radio_is(&mut self, leaves: Option<&Leaves>, stay: Stay, now: Instant) -> Option<Instant>;

    /// The peers that have a link, the group among them.
    fn links_now(&self) -> PeerSet<PEERS>;

    /// The peers at whom a pass looks, the group always: each other peer is plain ([`Part::looks`]).
    fn looks_now(&self) -> PeerSet<PEERS>;

    /// Those who have a link and are not among [`Self::looks_now`], and whose data goes: whole, where the
    /// radio is on their channel and nothing is silent there.
    fn plain_go(&self) -> PeerSet<PEERS>;

    /// Of those that were changed a pass looks at the plain no more ([`Part::finds_plain`]).
    fn finds_plain(&mut self);

    /// The peers of whose key a write may wait, with a link or without; the group always.
    fn key_writes(&self) -> PeerSet<PEERS>;

    /// `peer`'s link, when it has one.
    fn link_of(&self, peer: Peer<PEERS>) -> Option<&PeerLink>;

    /// Since when `peer`'s data waits, its link held or the client asleep; `None` for one
    /// that listens and carries, or that has no link. Of a client that polled one queue goes
    /// meanwhile ([`Parts::goes`]).
    fn waits_since(&self, peer: Peer<PEERS>) -> Option<Instant>;

    /// The TID that what the network asked for goes by to `peer` now
    /// ([`DataPlane::tid`]).
    fn tid(&self, peer: Peer<PEERS>, asked: WmmUserPriority) -> Option<WmmUserPriority>;

    /// `queue`, when buffers are granted for it: whose TID is not named, whose
    /// link has its key when it is protected, and whose client has no answer to a poll on its
    /// way.
    fn grantee(&self, queue: QueueId<PEERS>) -> Option<QueueId<PEERS>>;

    /// How long the front of `queue`'s next frame is, when a buffer may be lent for it
    /// ([`DataPlane::may_lend`]).
    fn may_lend(&self, port: &P, queue: QueueId<PEERS>) -> Option<FrontLength>;

    /// Lay the frame the network wrote for `peer` in `room` ([`DataPlane::lay`]).
    ///
    /// # Errors
    ///
    /// The frame is lost.
    fn lay<const MSDU: usize>(
        &mut self,
        port: &mut P,
        peer: Peer<PEERS>,
        room: P::Room,
        payload: Length<MSDU>,
        now: Instant,
    ) -> Result<(), NotTaken>;

    /// The oldest frame of `queue`, whose record this is, was withdrawn for its buffer
    /// ([`DataPlane::gave_up`]).
    fn gave_up(&mut self, queue: QueueId<PEERS>, record: &Frame);

    /// Publish the frames at the head of `queue`, or withdraw a head that is not to go any
    /// more ([`DataPlane::attempt`]). What it does of a poll's answer the client's state
    /// follows.
    fn attempt<E, D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        queue: QueueId<PEERS>,
        form: Form,
        starting: &mut Turns<'_, D>,
        events: &mut E,
    ) -> Attempt
    where
        E: EventSink<DataEvent>,
        D: BackoffSource;

    /// Make the frames of `queue` that wait ready behind the chain that its hardware queue has out
    /// ([`DataPlane::prepare`]). Of the group's none is.
    fn prepare<D>(
        &mut self,
        port: &mut P,
        queue: QueueId<PEERS>,
        starting: &mut Turns<'_, D>,
    ) -> Prepared
    where
        D: BackoffSource;

    /// What an attempt of `queue`'s last aggregate costs the air; none where it is not known.
    fn costs(&self, queue: QueueId<PEERS>) -> Option<AirTime>;

    /// Settle the first chain the port ended, by the BSS and the link of the part its queue
    /// is of ([`DataPlane::completed`]). The chain that is ready behind it goes first, where its queue
    /// is one of `may` and each frame of the ended one was acknowledged.
    fn completed<E, D>(
        &mut self,
        port: &mut P,
        may: [Option<QueueId<PEERS>>; 4],
        starting: &mut Turns<'_, D>,
        events: &mut E,
    ) -> Option<Completed<P::Ack, P::BlockAck, P::Denial, PEERS>>
    where
        E: EventSink<DataEvent>,
        D: BackoffSource;

    /// Write `peer`'s key that waits, once its air is quiet: what was written last. `None` when
    /// none waits, its air is not quiet, or the data does not flow.
    fn write_key<E: EventSink<DataEvent>>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) -> Option<Keyed>;

    /// The place of a pairwise key, whose key was written or does not come: the station's is kept
    /// for the end of the command that brought it, and any other is given back.
    fn keep(&mut self, _peer: Peer<PEERS>, room: EmptyKeyRoom) -> Option<EmptyKeyRoom> {
        Some(room)
    }

    /// One that is given back lies with its key.
    fn lies(&mut self, peer: Peer<PEERS>, room: EmptyKeyRoom);

    /// The place that lies with `peer`'s key, once.
    fn key_room(&mut self, peer: Peer<PEERS>) -> Option<EmptyKeyRoom>;

    /// Whether a client whose data goes sleeps: then the access point's group waits.
    fn sleeper(&self) -> Sleeper {
        Sleeper::None
    }

    /// The group's data waited for a sleeper, and goes from `now` on.
    fn group_goes_from(&mut self, _now: Instant) {}

    /// End the group's window, when what goes in it has gone ([`GroupPeer::end_window`]).
    fn end_window(&mut self, _port: &P, _queues: &TxQueues<PEERS>) {}

    /// Whether the group's window is open.
    fn window(&self) -> WindowIs {
        WindowIs::Shut
    }

    /// The peers whose data waits for the group's: the clients, while its window is open and a frame
    /// of it is on the air, may go, or is being written: all of the group's frames go before any
    /// frame to one client (IEEE Std 802.11-2024, 11.2.3.4).
    ///
    /// The wait for a frame that is being written has its bound: the buffer is lent as the frame
    /// before it goes, so the network has the whole flight of that one to answer.
    fn behind(&self, _port: &P) -> PeerSet<PEERS> {
        PeerSet::EMPTY
    }

    /// End the group's link ([`GroupPeer::unlink`]).
    fn unlink_group<E: EventSink<DataEvent>>(&mut self, _port: &mut P, _events: &mut E) {}

    /// The data stops: the link of `peer` ends, the group's too, as [`super::Reach::unlink`] ends one
    /// but for the peer's names at the network and in the queues.
    fn ends_link<E: EventSink<DataEvent>>(
        &mut self,
        peer: Peer<PEERS>,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        port: &mut P,
        events: &mut E,
    );

    /// The key of `peer` that waits does not come: its place, empty.
    fn forget_key(&mut self, peer: Peer<PEERS>) -> Option<EmptyKeyRoom>;

    /// The data stops, its links ended: what the interfaces wrote themselves is withdrawn, and what
    /// their reorders retain and what waits for the network goes back.
    fn stops(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        port: &mut P,
        now: Instant,
    );

    /// The radio stopped: every place of the interfaces rests, the group's too, and what they wrote
    /// themselves is withdrawn.
    fn rests(&mut self, stopped: &Stopped<'id>, port: &mut P);

    /// The number of each draining TID whose list in the port is empty is named
    /// ([`super::NamePlace::Named`]).
    fn drained(&mut self, port: &P);

    /// A round read the ring: the receive agreements' waits ([`Links::tick`]).
    fn tick<N, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    );

    /// Each interface looks at its two lines ([`Line::look`]), and writes what it owes a peer next,
    /// once what it wrote before left the port.
    fn write_own(&mut self, port: &mut P, now: Instant);

    /// It is `now`: the silence of a station's network begins or ends. Asked before who goes.
    fn quiet_passes(&mut self, _now: Instant) {}

    /// Whether a frame but the network's lies in the port ([`Part::own_frames`]).
    fn own_frames(&self, port: &P) -> OwnFrames;

    /// The buffers that the port keeps from the network, for what the interfaces write themselves
    /// and for the blocks that their controllers are owed.
    fn kept_back(&self) -> usize;

    /// Publish what the interfaces wrote themselves, behind the open gate. Of an access point
    /// nothing goes before the group's frames behind a DTIM beacon. `more` says whether data waits
    /// for a client.
    fn publish_own<D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Turns<'_, D>,
        turn: OwnTurn,
        more: &impl Fn(&P, Peer<PEERS>) -> BufferedTraffic,
    ) -> Publishing
    where
        D: BackoffSource;

    /// How what the interface of `role` wrote settles.
    fn own_settling(&self, role: VifRole, now: Instant) -> Settling<'_, P::Caps>;

    /// How the frame of `record`, of a line of the interface of `role`, goes, while it is not given
    /// up.
    fn own_manner(&self, role: VifRole, record: &Frame) -> Option<Manner>;

    /// A chain of an interface's own list ended.
    fn own_ended(&mut self, ended: OwnEnded, now: Instant);

    /// The peer whose frame from `transmitter` to `receiver` is, and whether its link carries;
    /// `None` for one of no link of ours.
    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<PEERS>, Carrying)>;

    /// The own addresses of the interfaces.
    fn own(&self) -> OwnAddresses;

    /// Take the staged unit of `handle`: the part it is for does ([`Receive::staged`]), or it
    /// is nobody's ([`Receive::foreign`]).
    fn staged<N: Receives<P::Lent, PEERS>, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id, P::Held>,
    );

    /// Deliver what the reorder released ([`Receive::ready`]).
    fn ready<N: Receives<P::Lent, PEERS>, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    );

    /// The agreement whose hole is the oldest of all, of the interfaces whose data flows,
    /// stops waiting: what it retained behind it is released.
    fn hole_gives_way(&mut self, now: Instant);

    /// The units the receive agreements retain.
    fn retained(&self) -> Length<STAGING>;

    /// The earliest deadline of the receive agreements of the interfaces whose data flows.
    fn deadline(&self) -> Option<Instant>;
}

/// A settled chain, and what became of the one that was ready behind it.
pub struct Completed<K, B, D, const PEERS: usize> {
    pub settled: Settled<K, B, D, PEERS>,
    pub next: NextIs<PEERS>,
}

/// What a settlement did of the chain that was ready behind the one it settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextIs<const PEERS: usize> {
    /// It was not asked about: none was ready, or the one ahead had no answer.
    NotAsked,
    /// It is on the air, this queue's, its last frame's number this.
    Went(
        QueueId<PEERS>,
        oer_protocols_ieee80211_wire::sequence::SequenceNumber,
    ),
    /// The one ahead was not acknowledged whole.
    Missed,
    /// It may not go now, or a frame of it outlived its time.
    Held,
}

/// The answer of a station alone, which has no group.
macro_rules! alone {
    ($parts:expr, $peer:expr, |$part:ident, $own:ident| $answer:expr,
        |$clients:ident, $group:ident| $of_group:expr) => {{
        let ($part, _) = $parts;
        let $own = PeerOf::<Station, 1>::alone($peer);
        $answer
    }};
}

/// The answer of an access point alone: of the client that the peer is, or of the group.
macro_rules! member {
    ($parts:expr, $peer:expr, |$part:ident, $own:ident| $answer:expr,
        |$clients:ident, $group:ident| $of_group:expr) => {{
        let (access_point, group, _) = $parts;
        match Member::<CLIENTS>::of($peer) {
            Member::Client(client) => {
                let ($part, $own) = (access_point, client);
                $answer
            }
            Member::Group => {
                let ($clients, $group) = (access_point, group);
                $of_group
            }
        }
    }};
}

/// The answer of the part of [`Both`] that has the peer.
macro_rules! whose {
    ($parts:expr, $peer:expr, |$part:ident, $own:ident| $answer:expr,
        |$clients:ident, $group:ident| $of_group:expr) => {{
        let (station, access_point, group, ..) = $parts;
        match Whose::<CLIENTS>::of($peer) {
            Whose::Station(own) => {
                let ($part, $own) = (station, own);
                $answer
            }
            Whose::AccessPoint(Member::Client(client)) => {
                let ($part, $own) = (access_point, client);
                $answer
            }
            Whose::AccessPoint(Member::Group) => {
                let ($clients, $group) = (access_point, group);
                $of_group
            }
        }
    }};
}

/// The questions of one peer or queue, answered by the part `$at` finds: the same for each
/// tuple of parts. `$at!(parts, peer, |part, own| answer, |clients, group| answer)` names the part
/// and the peer as it does, or the group beside the part of its access point.
macro_rules! of_one_part {
    ($at:ident, $peers:tt) => {
        fn lies(&mut self, peer: Peer<$peers>, room: EmptyKeyRoom) {
            $at!(
                self,
                peer,
                |part, own| part.keys.change(own.index()).lies(room),
                // A group's key crosses in none.
                |_ap, _group| ()
            )
        }

        fn key_room(&mut self, peer: Peer<$peers>) -> Option<EmptyKeyRoom> {
            $at!(
                self,
                peer,
                |part, own| part.keys.change(own.index()).take_home(),
                |_ap, _group| None
            )
        }

        fn ends_link<E: EventSink<DataEvent>>(
            &mut self,
            peer: Peer<$peers>,
            receive: &mut Receive<'_, 'id, P::Held, STAGING>,
            port: &mut P,
            events: &mut E,
        ) {
            $at!(
                self,
                peer,
                |part, own| part.ends_link(own, receive, port, events),
                |_ap, group| group.unlink(QueueId::new(peer, GROUP_TID), port, events)
            )
        }

        fn forget_key(&mut self, peer: Peer<$peers>) -> Option<EmptyKeyRoom> {
            $at!(
                self,
                peer,
                |part, own| part.keys.change(own.index()).forget(),
                |_ap, _group| None
            )
        }

        fn link_of(&self, peer: Peer<$peers>) -> Option<&PeerLink> {
            $at!(
                self,
                peer,
                |part, own| part.plane.link_of(own),
                |_ap, group| group.link_of()
            )
        }

        fn goes(&self, peer: Peer<$peers>) -> Goes {
            $at!(
                self,
                peer,
                |part, own| part.goes(own),
                |ap, group| match ap.radio.air {
                    Air::Here => group.goes(ap.rule.is(), ap.sleeper()),
                    Air::Rests | Air::Away => Goes::Nothing,
                }
            )
        }

        fn reply_waits(&self, peer: Peer<$peers>) -> BufferedTraffic {
            $at!(
                self,
                peer,
                |part, own| part.reply_waits(own),
                |_ap, _group| BufferedTraffic::Clear
            )
        }

        fn poll_is(&mut self, peer: Peer<$peers>, next: Retrieval) {
            $at!(
                self,
                peer,
                |part, own| part.poll_is(own, next),
                |_ap, _group| {}
            );
        }

        fn waits_since(&self, peer: Peer<$peers>) -> Option<Instant> {
            $at!(
                self,
                peer,
                |part, own| part.waits_since(own),
                |_ap, _group| None
            )
        }

        fn tid(&self, peer: Peer<$peers>, asked: WmmUserPriority) -> Option<WmmUserPriority> {
            $at!(
                self,
                peer,
                |part, own| part.plane.tid(own, asked),
                |_ap, _group| Some(GROUP_TID)
            )
        }

        fn grantee(&self, queue: QueueId<$peers>) -> Option<QueueId<$peers>> {
            let takes = $at!(
                self,
                queue.peer(),
                |part, own| part.takes_grants(own.queue(queue.tid())),
                |ap, group| group.goes(ap.rule.is(), ap.sleeper()) != Goes::Nothing
            );
            takes.then_some(queue)
        }

        fn may_lend(&self, port: &P, queue: QueueId<$peers>) -> Option<FrontLength> {
            // A client that sleeps is sent one frame, so it is lent one buffer; one frame of the
            // group lies ahead.
            if self.goes(queue.peer()) != Goes::All && here(port, queue) != 0 {
                return None;
            }
            $at!(
                self,
                queue.peer(),
                |part, own| part
                    .plane
                    .may_lend(port, own.queue(queue.tid()), part.rule.is())
                    .ok(),
                |ap, group| group.may_lend(port, queue, ap.rule.is())
            )
        }

        fn lay<const MSDU: usize>(
            &mut self,
            port: &mut P,
            peer: Peer<$peers>,
            room: P::Room,
            payload: Length<MSDU>,
            now: Instant,
        ) -> Result<(), NotTaken> {
            $at!(
                self,
                peer,
                |part, own| {
                    let Part {
                        plane, keys, rule, ..
                    } = &mut **part;
                    let key = keys.change(own.index());
                    let place = key.at();
                    let seals = Seals::of(rule.is(), || key.transmit());
                    plane.lay(port, own, room, payload, now, (place, seals))
                },
                |ap, group| {
                    let rule = ap.rule.is();
                    group.lay(port, &mut ap.plane.own, room, payload, (rule, now))
                }
            )
        }

        fn gave_up(&mut self, queue: QueueId<$peers>, record: &Frame) {
            $at!(
                self,
                queue.peer(),
                |part, own| {
                    if let Some(linked) = part.plane.linked_mut(own) {
                        linked.gave_up(queue.tid(), record.sequence);
                    }
                    part.own_came(own::left(record));
                },
                |_ap, _group| {}
            );
        }

        fn attempt<E, D>(
            &mut self,
            port: &mut P,
            gate: &OpenGate<'_, 'id>,
            queue: QueueId<$peers>,
            form: Form,
            starting: &mut Turns<'_, D>,
            events: &mut E,
        ) -> Attempt
        where
            E: EventSink<DataEvent>,
            D: BackoffSource,
        {
            $at!(
                self,
                queue.peer(),
                |part, own| {
                    let queue = own.queue(queue.tid());
                    let key = part.keys.place(own.index()).installed();
                    let rule = part.rule.is();
                    let order = Order { form, rule, key };
                    let (did, came) = port.on_channel(|port, on| {
                        let mut given = part.goes_behind(on, queue);
                        let mut starting = Starting {
                            now: starting.now,
                            rates: &mut Minted::new(on),
                            draws: &mut *starting.draws,
                        };
                        let order = (order, given.as_mut());
                        let did =
                            part.plane
                                .attempt(port, gate, queue, order, &mut starting, events);
                        (did, given.map_or(Came::Nothing, |given| given.came))
                    });
                    part.own_came(came);
                    // Of an ended link nothing goes, and nothing is learned.
                    let Some(linked) = part.plane.linked_mut(own) else {
                        return did;
                    };
                    let kept = &mut linked.kept;
                    if let Attempt::Dropped(GivenUp::After(attempts)) = did {
                        let left = AloneLeft::GivenUp;
                        let lesson = RateLesson::Single { attempts, left };
                        kept.learns::<P::Ack, P::BlockAck, P::Denial>(lesson, starting.now);
                    }
                    match (form, &did) {
                        (Form::Alone(_), Attempt::Went) => {
                            kept.poll_is(Retrieval::Sent(queue.tid()));
                        }
                        // What answered the poll is given up; of one not answered yet the next
                        // frame does.
                        (Form::Alone(_), Attempt::Dropped(_)) => kept.answered(queue.tid()),
                        (Form::Alone(_), Attempt::Busy | Attempt::Waits)
                        | (Form::Fits | Form::Whole | Form::Given, _) => {}
                    }
                    did
                },
                |ap, group| {
                    let more = match form {
                        Form::Alone(more) => more,
                        Form::Fits | Form::Whole | Form::Given => BufferedTraffic::Clear,
                    };
                    let air = ap.plane.air(GROUP_CATEGORY);
                    group.attempt(
                        port,
                        gate,
                        air,
                        (queue, ap.rule.is(), more),
                        starting,
                        events,
                    )
                }
            )
        }

        fn prepare<D>(
            &mut self,
            port: &mut P,
            queue: QueueId<$peers>,
            starting: &mut Turns<'_, D>,
        ) -> Prepared
        where
            D: BackoffSource,
        {
            $at!(
                self,
                queue.peer(),
                |part, own| {
                    let order = Order {
                        form: Form::Fits,
                        rule: part.rule.is(),
                        key: part.keys.place(own.index()).installed(),
                    };
                    port.on_channel(|port, on| {
                        let mut starting = Starting {
                            now: starting.now,
                            rates: &mut Minted::new(on),
                            draws: &mut *starting.draws,
                        };
                        part.plane
                            .prepare(port, own.queue(queue.tid()), order, &mut starting)
                    })
                },
                |_ap, _group| Prepared::Nothing
            )
        }

        fn costs(&self, queue: QueueId<$peers>) -> Option<AirTime> {
            $at!(
                self,
                queue.peer(),
                |part, own| part
                    .plane
                    .linked(own)
                    .and_then(|linked| linked.costs(queue.category())),
                |_ap, _group| None
            )
        }

        fn completed<E, D>(
            &mut self,
            port: &mut P,
            may: [Option<QueueId<$peers>>; 4],
            starting: &mut Turns<'_, D>,
            events: &mut E,
        ) -> Option<Completed<P::Ack, P::BlockAck, P::Denial, $peers>>
        where
            E: EventSink<DataEvent>,
            D: BackoffSource,
        {
            let channel = port.channel();
            let parts = &*self;
            let Turns { now, draws } = starting;
            let now = *now;
            let mut next = NextIs::NotAsked;
            let goes = |behind: Behind<'_, TxList<$peers>, Frame, SentOf<P>>| {
                let (TxList::Data(ended), TxList::Data(ready)) =
                    (behind.ended.queue, behind.ready.queue)
                else {
                    next = NextIs::Held;
                    return None;
                };
                let holds = $at!(
                    parts,
                    ended.peer(),
                    |part, own| part.current(own.queue(ended.tid()), behind.ended.head),
                    |_ap, _group| None
                );
                if !holds.is_some_and(|holds| whole(&behind.ended, behind.sent, holds)) {
                    next = NextIs::Missed;
                    return None;
                }
                let role = $at!(
                    parts,
                    ended.peer(),
                    |_part, own| own.role(),
                    |_ap, _group| VifRole::AccessPoint
                );
                let start = $at!(
                    parts,
                    ready.peer(),
                    |part, own| Some(own)
                        .filter(|_| may.contains(&Some(ready)))
                        .and_then(|own| part.plane.starts(
                            own.queue(ready.tid()),
                            &behind.ready,
                            role,
                            now,
                            &mut **draws
                        )),
                    |_ap, _group| None
                );
                next = match start {
                    Some(_) => NextIs::Went(ready, behind.ready.last.sequence),
                    None => NextIs::Held,
                };
                start
            };
            let settled = settle_one(
                port,
                |queue| {
                    $at!(
                        parts,
                        queue.peer(),
                        |part, _own| part.plane.settling(now),
                        |ap, _group| ap.plane.settling(now)
                    )
                },
                |queue, record| {
                    $at!(
                        parts,
                        queue.peer(),
                        |part, own| part.current(own.queue(queue.tid()), record),
                        |_ap, group| group.current(record)
                    )
                },
                |plan| {
                    $at!(
                        parts,
                        plan.queue.peer(),
                        |part, own| part.transmissions(own, channel),
                        // It goes on the air once.
                        |_ap, _group| 1
                    )
                },
                OwnReads {
                    settling: |role| parts.own_settling(role, now),
                    manner: |role, record: &Frame| parts.own_manner(role, record),
                },
                goes,
                events,
            )?;
            let ended = match settled {
                Settled::Data(ended) => ended,
                Settled::Own(ended) => {
                    self.own_ended(ended, now);
                    return Some(Completed {
                        settled: Settled::Own(ended),
                        next,
                    });
                }
            };
            let queue = ended.queue;
            let settled = Settled::Data($at!(
                self,
                queue.peer(),
                |part, own| {
                    part.plane
                        .settled(own.queue(queue.tid()), &ended, now, port, events);
                    part.own_came(ended.given);
                    let reported = part.sounding_report(own);
                    // Its link may have ended while the chain was on the air.
                    if let Some(linked) = part.plane.linked_mut(own) {
                        if let Some(lesson) = ended.lesson {
                            linked.kept.learns(lesson, now);
                        }
                        // What answered a poll was delivered or given up.
                        if ended.kept == 0 || ended.delivered != 0 {
                            linked.kept.answered(queue.tid());
                        }
                        if ended.delivered != 0 {
                            linked.kept.answered_by_another();
                        }
                    }
                    // What the end taught the controller may have moved it.
                    if let Some(report) = part.sounding_report(own)
                        && reported != Some(report)
                    {
                        port.set_values(ValueCommand::SetSoundingReport(report));
                    }
                    ended
                },
                |ap, group| {
                    ap.plane.contended(GROUP_CATEGORY, ended.window);
                    if ended.kept != 0 {
                        group.kept();
                    }
                    // Nobody answers a frame to the group: it teaches nothing.
                    Ended {
                        lesson: None,
                        ..ended
                    }
                }
            ));
            // Behind the settlement of the one ahead, which reads which chain was given last.
            if let NextIs::Went(queue, last) = next {
                $at!(
                    self,
                    queue.peer(),
                    |part, own| {
                        if let Some(linked) = part.plane.linked_mut(own) {
                            linked.next_went(queue.category(), last);
                        }
                    },
                    |_ap, _group| ()
                );
                self.data_went(queue.category());
            }
            Some(Completed { settled, next })
        }

        fn write_key<E: EventSink<DataEvent>>(
            &mut self,
            peer: Peer<$peers>,
            port: &mut P,
            events: &mut E,
        ) -> Option<Keyed> {
            $at!(
                self,
                peer,
                |part, own| part.write_key(own, port, events),
                |_ap, group| {
                    // Of the group a key's removal alone waits.
                    if group.key_is() != GroupKeyIs::Leaving {
                        #[cfg(test)]
                        assert!(group.write_key(port).is_none());
                        return None;
                    }
                    if !quiet(port, peer) {
                        return None;
                    }
                    group.write_key(port).map(|written| Keyed {
                        written,
                        home: None,
                    })
                }
            )
        }
    };
}

/// What the radio asks of a group beside the part of its access point.
macro_rules! of_the_group {
    ($parts:pat, $ap:ident, $group:ident) => {
        fn sleeper(&self) -> Sleeper {
            let $parts = self;
            let _ = $group;
            $ap.sleeper()
        }

        fn window(&self) -> WindowIs {
            let $parts = self;
            let _ = $ap;
            $group.window()
        }

        fn group_goes_from(&mut self, now: Instant) {
            let $parts = self;
            let _ = $ap;
            $group.let_go(now);
        }

        fn end_window(&mut self, port: &P, queues: &TxQueues<PEERS>) {
            let $parts = self;
            let _ = $ap;
            let queue = QueueId::new(names::group(), GROUP_TID);
            if $group.window() == WindowIs::Open {
                $group.end_window(queue, port, more_than(queues, port, queue.peer(), 0));
            }
        }

        fn behind(&self, port: &P) -> PeerSet<PEERS> {
            let $parts = self;
            if $group.window() == WindowIs::Shut {
                return PeerSet::EMPTY;
            }
            let queue = QueueId::new(names::group(), GROUP_TID);
            // A group that has no buffer, or no key, lets the clients go: their frames may have
            // every buffer, and a key comes when its controller brings one.
            let on_air = port.queue(queue.list()).out.get() != 0;
            let may_go =
                here(port, queue) != 0 && $group.goes($ap.rule.is(), $ap.sleeper()) == Goes::First;
            if on_air || may_go {
                Client::<CLIENTS>::names(PeerSet::ALL)
            } else {
                PeerSet::EMPTY
            }
        }

        fn unlink_group<E: EventSink<DataEvent>>(&mut self, port: &mut P, events: &mut E) {
            let $parts = self;
            let _ = $ap;
            $group.unlink(QueueId::new(names::group(), GROUP_TID), port, events);
        }
    };
}

/// The group's place.
fn the_group<const PEERS: usize>() -> PeerSet<PEERS> {
    let mut set = PeerSet::EMPTY;
    set.insert(names::group::<PEERS>().index());
    set
}

/// The group's place, while it is linked.
fn group_now<const GROUPS: usize, const PEERS: usize>(
    group: &GroupPeer<'_, GROUPS>,
) -> PeerSet<PEERS> {
    match group.link_of() {
        Some(_) => the_group(),
        None => PeerSet::EMPTY,
    }
}

/// Where the radio is for a station when it left for whom `leaves` says: away for a while, its link
/// rests; for good, it stands on its channel.
const fn air_of_the_station(leaves: Option<&Leaves>) -> Air {
    match leaves {
        Some(Leaves::Station) => Air::Away,
        Some(Leaves::Home | Leaves::Widens | Leaves::Bss(_) | Leaves::Sleep) | None => Air::Here,
    }
}

/// See [`Parts::radio_is`], of an access point.
fn radio_is_of<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: AccessPointTickets,
    Pace: RateControl,
    const PEERS: usize,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    access_point: &mut Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
    of_the_group: &mut GroupPeer<'id, GROUPS>,
    lane: &mut AccessPointLane<'r, T, P::Block, P::Caps, CLIENTS>,
    (leaves, stay): (Option<&Leaves>, Stay),
    now: Instant,
) -> Option<Instant> {
    let clock = access_point.clock.is();
    let (air, next) = match leaves {
        Some(Leaves::Station) => (Air::Away, None),
        Some(Leaves::Home | Leaves::Widens | Leaves::Bss(_) | Leaves::Sleep) | None => {
            lane.stands(leaves, clock, now)
        }
    };
    access_point.radio = Radio { air, stay };
    if air != Air::Here {
        of_the_group.rests();
    }
    next
}

/// See [`Parts::beat`].
fn beat_of<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: AccessPointTickets,
    Pace: RateControl,
    const PEERS: usize,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    access_point: &mut Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
    of_the_group: &mut GroupPeer<'id, GROUPS>,
    lane: &mut AccessPointLane<'r, T, P::Block, P::Caps, CLIENTS>,
    port: &mut P,
    queues: &TxQueues<PEERS>,
    now: Instant,
) -> Beaten {
    // One that stops writes no beacon more, though its TSF runs until its keys are gone.
    let (BssIs::Runs(bss), StopPlace::Free | StopPlace::Waits(_)) = (&mut lane.bss, &lane.stop)
    else {
        return Beaten::AsBefore;
    };
    let waits =
        |part: &Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
         port: &P| {
            let mut waiting = ApWaiting::NONE;
            for client in Client::<CLIENTS>::every() {
                let data = more_than(queues, port, client.peer(), 0);
                if part.sleeps(client)
                    && either(part.reply_waits(client), data) == BufferedTraffic::Buffered
                {
                    waiting.mark(client.index().widen());
                }
            }
            waiting
        };
    let group = QueueId::new(names::group(), GROUP_TID);
    let announces = &*of_the_group;
    let announced =
        |part: &Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
         port: &P| {
            announces.traffic(
                part.rule.is(),
                part.sleeper(),
                more_than(queues, port, group.peer(), 0),
            )
        };
    match access_point.beats(port, bss, (waits, announced), now) {
        Beat::Opens => of_the_group.open(group, port, bss.facts.window, now),
        Beat::Rests => of_the_group.rests(),
        Beat::Goes => return Beaten::AsBefore,
    }
    Beaten::Changed
}

/// The parts of a radio that is a station: its interface, and the places of the commands that its
/// controller gives with tickets `T`.
pub type StationParts<
    'r,
    'id,
    P,
    Pace,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
    T = (),
> = (
    Occupied<'r, Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>,
    StationLane<T, <P as TxTypes>::Block, <P as PortBase<'id>>::Caps>,
);

/// The parts of a radio that is an access point of `CLIENTS` clients: its interface, and its
/// group, which has the group key slots, and the places of the commands that its controller gives
/// with tickets `T`.
pub type AccessPointParts<
    'r,
    'id,
    P,
    Pace,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
    T = (),
> = (
    Occupied<'r, Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>>,
    Occupied<'r, GroupPeer<'id, GROUPS>>,
    Occupied<
        'r,
        AccessPointLane<'r, T, <P as TxTypes>::Block, <P as PortBase<'id>>::Caps, CLIENTS>,
    >,
);

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T,
    Pace: RateControl,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> Parts<'id, P, 1, BYTES, FRAMES, STAGING>
    for StationParts<'r, 'id, P, Pace, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    const OWN_BLOCKS: usize = own::own_blocks::<Station>();
    const MOST_RETAINED: usize = WINDOW;

    type Whose = PeerOf<Station, 1>;

    fn whose(peer: Peer<1>) -> PeerOf<Station, 1> {
        PeerOf::alone(peer)
    }

    fn waits(&self, port: &P, queues: &TxQueues<1>) -> WhoWaits {
        let peer = PeerOf::<Station, 1>::ACCESS_POINT.peer();
        let data = more_than(queues, port, peer, 0) == BufferedTraffic::Buffered;
        if data || self.0.says_something() || self.1.waits() {
            WhoWaits::Somebody
        } else {
            WhoWaits::Nobody
        }
    }

    fn stayed(&mut self) {
        self.1.air.slept();
    }

    fn data_ended(&mut self, _: Peer<1>, now: Instant) {
        self.1.air.works(now);
    }

    of_one_part!(alone, 1);

    fn stops(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        port: &mut P,
        now: Instant,
    ) {
        self.0.stops(receive, port, now);
    }

    fn rests(&mut self, stopped: &Stopped<'id>, port: &mut P) {
        self.0.rests(stopped, port);
    }

    fn links_now(&self) -> PeerSet<1> {
        self.0.links_now()
    }

    fn looks_now(&self) -> PeerSet<1> {
        self.0.looks_now()
    }

    fn plain_go(&self) -> PeerSet<1> {
        self.0.plain_go()
    }

    fn finds_plain(&mut self) {
        self.0.finds_plain();
    }

    fn key_writes(&self) -> PeerSet<1> {
        self.0.key_writes()
    }

    fn gives(&self, into: &mut QueueSet<1>) {
        self.0.gives(into);
    }

    fn given(&self, into: &mut QueueSet<1>) {
        self.0.given_queues(into);
    }

    fn keep(&mut self, _peer: Peer<1>, room: EmptyKeyRoom) -> Option<EmptyKeyRoom> {
        self.1.keep(room)
    }

    fn radio_is(&mut self, leaves: Option<&Leaves>, stay: Stay, now: Instant) -> Option<Instant> {
        self.0.station_is(leaves, stay, now);
        None
    }

    fn write_own(&mut self, port: &mut P, now: Instant) {
        self.0.write_own(port, now);
    }

    fn quiet_passes(&mut self, now: Instant) {
        self.0.plane.quiet_passes(now);
    }

    fn own_frames(&self, port: &P) -> OwnFrames {
        self.0.own_frames(port)
    }

    fn publish_own<D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Turns<'_, D>,
        turn: OwnTurn,
        more: &impl Fn(&P, Peer<1>) -> BufferedTraffic,
    ) -> Publishing
    where
        D: BackoffSource,
    {
        self.0.publish_own(port, gate, starting, (turn, None), more)
    }

    fn data_went(&mut self, category: WmmAccessCategory) {
        self.0.data_went(category);
    }

    fn own_settling(&self, _role: VifRole, now: Instant) -> Settling<'_, P::Caps> {
        self.0.plane.settling(now)
    }

    fn own_manner(&self, _role: VifRole, record: &Frame) -> Option<Manner> {
        self.0.own_manner(record)
    }

    fn kept_back(&self) -> usize {
        self.0.kept_back()
    }

    fn own_ended(&mut self, ended: OwnEnded, now: Instant) {
        self.0.own_ended(ended, now);
    }

    type Addresses = IndividualAddress;

    fn addresses(&mut self, own: IndividualAddress) {
        self.0.own = own;
    }

    fn drained(&mut self, port: &P) {
        self.0.drained(port);
    }

    fn tick<N, C: Told<'id, P::Lent, P::Meta, 1>>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, 1>,
    ) {
        self.0.tick(section);
    }

    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<1>, Carrying)> {
        self.0.sender(receiver, transmitter)
    }

    fn own(&self) -> OwnAddresses {
        OwnAddresses::One(VifRole::Station, self.0.own)
    }

    fn staged<N: Receives<P::Lent, 1>, C: Told<'id, P::Lent, P::Meta, 1>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, 1>,
        handle: UnitHandle<'id, P::Held>,
    ) {
        let own = self.own();
        let (part, lane) = self;
        let view = section.view(&handle);
        lane.air
            .heard(view.head, part.names_bss.as_ref(), section.now());
        match own.whose(&view) {
            Some(readers) => receive.staged(section, part.links(), Length::ZERO, (handle, readers)),
            None => {
                receive.foreign(section, handle);
            }
        }
    }

    fn ready<N: Receives<P::Lent, 1>, C: Told<'id, P::Lent, P::Meta, 1>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, 1>,
    ) {
        receive.ready(section, self.0.links(), Length::ZERO);
    }

    fn hole_gives_way(&mut self, now: Instant) {
        self.0.hole_gives_way(now);
    }

    fn retained(&self) -> Length<STAGING> {
        self.0.agreements.retained()
    }

    fn deadline(&self) -> Option<Instant> {
        let idles = self.1.idles_until();
        self.0.deadline().into_iter().chain(idles).min()
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T: AccessPointTickets,
    Pace: RateControl,
    const PEERS: usize,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
    for AccessPointParts<'r, 'id, P, Pace, CLIENTS, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    const OWN_BLOCKS: usize = own::own_blocks::<AccessPoint>();
    const MOST_RETAINED: usize = WINDOW;

    type Whose = Member<CLIENTS>;

    fn whose(peer: Peer<PEERS>) -> Member<CLIENTS> {
        Member::of(peer)
    }

    fn keep(&mut self, peer: Peer<PEERS>, room: EmptyKeyRoom) -> Option<EmptyKeyRoom> {
        match Member::<CLIENTS>::of(peer) {
            Member::Client(client) => self.2.keep(client, room),
            Member::Group => Some(room),
        }
    }

    fn waits(&self, _: &P, _: &TxQueues<PEERS>) -> WhoWaits {
        if self.2.waits() {
            WhoWaits::Somebody
        } else {
            WhoWaits::Nobody
        }
    }

    fn data_ended(&mut self, _: Peer<PEERS>, _: Instant) {}

    of_one_part!(member, PEERS);

    fn stops(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        port: &mut P,
        now: Instant,
    ) {
        self.0.stops(receive, port, now);
    }

    fn rests(&mut self, stopped: &Stopped<'id>, port: &mut P) {
        self.0.rests(stopped, port);
        self.1.rest(stopped);
    }

    fn links_now(&self) -> PeerSet<PEERS> {
        self.0.links_now().or(group_now(&self.1))
    }

    fn looks_now(&self) -> PeerSet<PEERS> {
        self.0.looks_now().or(the_group())
    }

    fn plain_go(&self) -> PeerSet<PEERS> {
        self.0.plain_go()
    }

    fn finds_plain(&mut self) {
        self.0.finds_plain();
    }

    fn key_writes(&self) -> PeerSet<PEERS> {
        self.0.key_writes().or(the_group())
    }

    fn gives(&self, into: &mut QueueSet<PEERS>) {
        self.0.gives(into);
    }

    fn given(&self, into: &mut QueueSet<PEERS>) {
        self.0.given_queues(into);
    }

    fn may_leave(&self, leaves: &Leaves) -> Result<(), Stays> {
        self.2.may_leave(leaves)
    }

    fn radio_is(&mut self, leaves: Option<&Leaves>, stay: Stay, now: Instant) -> Option<Instant> {
        let (access_point, group, lane) = self;
        radio_is_of(access_point, group, lane, (leaves, stay), now)
    }

    fn write_own(&mut self, port: &mut P, now: Instant) {
        self.0.write_own(port, now);
    }

    fn own_frames(&self, port: &P) -> OwnFrames {
        self.0.own_frames(port)
    }

    fn publish_own<D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Turns<'_, D>,
        turn: OwnTurn,
        more: &impl Fn(&P, Peer<PEERS>) -> BufferedTraffic,
    ) -> Publishing
    where
        D: BackoffSource,
    {
        // The group's frames go first, but for a beacon.
        if turn != OwnTurn::Beacon && !self.behind(port).is_empty() {
            return Publishing::Nothing;
        }
        self.0.publish_own(port, gate, starting, (turn, None), more)
    }

    fn beat(&mut self, port: &mut P, queues: &TxQueues<PEERS>, now: Instant) -> Beaten {
        beat_of(&mut *self.0, &mut self.1, &mut self.2, port, queues, now)
    }

    fn rest_behind(&self, now: Instant) -> PeerSet<PEERS> {
        if !self.0.beacon_goes(now) {
            return PeerSet::EMPTY;
        }
        Client::<CLIENTS>::names(PeerSet::ALL).or(the_group())
    }

    fn data_went(&mut self, category: WmmAccessCategory) {
        self.0.data_went(category);
    }

    fn own_settling(&self, _role: VifRole, now: Instant) -> Settling<'_, P::Caps> {
        self.0.plane.settling(now)
    }

    fn own_manner(&self, _role: VifRole, record: &Frame) -> Option<Manner> {
        self.0.own_manner(record)
    }

    fn kept_back(&self) -> usize {
        self.0.kept_back()
    }

    fn own_ended(&mut self, ended: OwnEnded, now: Instant) {
        self.0.own_ended(ended, now);
    }

    of_the_group!((access_point, group, _), access_point, group);

    type Addresses = IndividualAddress;

    fn addresses(&mut self, own: IndividualAddress) {
        self.0.own = own;
    }

    fn drained(&mut self, port: &P) {
        self.0.drained(port);
    }

    fn tick<N, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        self.0.tick(section);
    }

    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<PEERS>, Carrying)> {
        self.0.sender(receiver, transmitter)
    }

    fn own(&self) -> OwnAddresses {
        OwnAddresses::One(VifRole::AccessPoint, self.0.own)
    }

    fn staged<N: Receives<P::Lent, PEERS>, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id, P::Held>,
    ) {
        let own = self.own();
        let part = &mut self.0;
        match own.whose(&section.view(&handle)) {
            Some(readers) if part.radio.air != Air::Away => {
                if self.2.looked_for(&section.view(&handle), part.own) == Looked::ForANetwork {
                    section.read(handle);
                    return;
                }
                receive.staged(section, part.links(), Length::ZERO, (handle, readers))
            }
            Some(_) | None => {
                receive.foreign(section, handle);
            }
        }
    }

    fn ready<N: Receives<P::Lent, PEERS>, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        receive.ready(section, self.0.links(), Length::ZERO);
    }

    fn hole_gives_way(&mut self, now: Instant) {
        self.0.hole_gives_way(now);
    }

    fn retained(&self) -> Length<STAGING> {
        self.0.agreements.retained()
    }

    fn deadline(&self) -> Option<Instant> {
        let beacon = self.2.deadline(&self.0);
        self.0.deadline().into_iter().chain(beacon).min()
    }
}

/// The parts of a radio that is a station and an access point of `CLIENTS` clients, whose
/// controllers' commands come with tickets `T` and `A`.
pub type Both<
    'r,
    'id,
    P,
    Pace,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
    T = (),
    A = (),
> = (
    Occupied<
        'r,
        Part<'r, 'id, P, Station, Pace, 1, STATION_GROUPS, STATION_AGREEMENTS, STAGING, WINDOW>,
    >,
    Occupied<'r, Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>>,
    Occupied<'r, GroupPeer<'id, GROUPS>>,
    StationLane<T, <P as TxTypes>::Block, <P as PortBase<'id>>::Caps>,
    Occupied<
        'r,
        AccessPointLane<'r, A, <P as TxTypes>::Block, <P as PortBase<'id>>::Caps, CLIENTS>,
    >,
);

/// Both are asked, the station first; a received frame is for one of them at most, as each
/// hears its own address and direction alone.
impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    T,
    A: AccessPointTickets,
    Pace: RateControl,
    const PEERS: usize,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>
    for Both<
        'r,
        'id,
        P,
        Pace,
        CLIENTS,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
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
    const OWN_BLOCKS: usize = own::own_blocks::<Station>() + own::own_blocks::<AccessPoint>();
    const MOST_RETAINED: usize = WINDOW;

    type Whose = Whose<CLIENTS>;

    fn whose(peer: Peer<PEERS>) -> Whose<CLIENTS> {
        Whose::of(peer)
    }

    fn waits(&self, port: &P, queues: &TxQueues<PEERS>) -> WhoWaits {
        let peer = PeerOf::<Station, 1>::ACCESS_POINT.peer();
        let data = more_than(queues, port, peer, 0) == BufferedTraffic::Buffered;
        if data || self.0.says_something() || self.3.waits() || self.4.waits() {
            WhoWaits::Somebody
        } else {
            WhoWaits::Nobody
        }
    }

    fn stayed(&mut self) {
        self.3.air.slept();
    }

    fn data_ended(&mut self, peer: Peer<PEERS>, now: Instant) {
        if peer == PeerOf::<Station, 1>::ACCESS_POINT.peer() {
            self.3.air.works(now);
        }
    }

    of_one_part!(whose, PEERS);

    fn stops(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        port: &mut P,
        now: Instant,
    ) {
        self.0.stops(receive, port, now);
        self.1.stops(receive, port, now);
    }

    fn rests(&mut self, stopped: &Stopped<'id>, port: &mut P) {
        self.0.rests(stopped, port);
        self.1.rests(stopped, port);
        self.2.rest(stopped);
    }

    fn links_now(&self) -> PeerSet<PEERS> {
        let clients = self.1.links_now();
        self.0.links_now().or(clients).or(group_now(&self.2))
    }

    fn looks_now(&self) -> PeerSet<PEERS> {
        let clients = self.1.looks_now();
        self.0.looks_now().or(clients).or(the_group())
    }

    fn plain_go(&self) -> PeerSet<PEERS> {
        self.0.plain_go().or(self.1.plain_go())
    }

    fn finds_plain(&mut self) {
        self.0.finds_plain();
        self.1.finds_plain();
    }

    fn key_writes(&self) -> PeerSet<PEERS> {
        let clients = self.1.key_writes();
        self.0.key_writes().or(clients).or(the_group())
    }

    fn gives(&self, into: &mut QueueSet<PEERS>) {
        self.0.gives(into);
        self.1.gives(into);
    }

    fn given(&self, into: &mut QueueSet<PEERS>) {
        self.0.given_queues(into);
        self.1.given_queues(into);
    }

    fn keep(&mut self, peer: Peer<PEERS>, room: EmptyKeyRoom) -> Option<EmptyKeyRoom> {
        match Self::whose(peer) {
            Whose::Station(_) => self.3.keep(room),
            Whose::AccessPoint(Member::Client(client)) => self.4.keep(client, room),
            Whose::AccessPoint(Member::Group) => Some(room),
        }
    }

    fn may_leave(&self, leaves: &Leaves) -> Result<(), Stays> {
        self.4.may_leave(leaves)
    }

    fn radio_is(&mut self, leaves: Option<&Leaves>, stay: Stay, now: Instant) -> Option<Instant> {
        let (station, access_point, group, _, lane) = self;
        station.station_is(leaves, stay, now);
        radio_is_of(access_point, group, lane, (leaves, stay), now)
    }

    fn write_own(&mut self, port: &mut P, now: Instant) {
        self.0.write_own(port, now);
        self.1.write_own(port, now);
    }

    fn quiet_passes(&mut self, now: Instant) {
        self.0.plane.quiet_passes(now);
    }

    fn own_frames(&self, port: &P) -> OwnFrames {
        match self.0.own_frames(port) {
            OwnFrames::None => self.1.own_frames(port),
            OwnFrames::Lie => OwnFrames::Lie,
        }
    }

    fn publish_own<D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Turns<'_, D>,
        turn: OwnTurn,
        more: &impl Fn(&P, Peer<PEERS>) -> BufferedTraffic,
    ) -> Publishing
    where
        D: BackoffSource,
    {
        if turn == OwnTurn::Beacon {
            return self.1.publish_own(port, gate, starting, (turn, None), more);
        }
        // The group's frames go first behind a DTIM beacon: of the station's those of its category
        // wait, as its data does.
        let group = !self.behind(port).is_empty();
        let but = group.then_some(GROUP_CATEGORY);
        let station = self.0.publish_own(port, gate, starting, (turn, but), more);
        if station != Publishing::Nothing || group {
            return station;
        }
        self.1.publish_own(port, gate, starting, (turn, None), more)
    }

    fn beat(&mut self, port: &mut P, queues: &TxQueues<PEERS>, now: Instant) -> Beaten {
        beat_of(&mut *self.1, &mut self.2, &mut self.4, port, queues, now)
    }

    fn rest_behind(&self, now: Instant) -> PeerSet<PEERS> {
        if !self.1.beacon_goes(now) {
            return PeerSet::EMPTY;
        }
        Client::<CLIENTS>::names(PeerSet::ALL).or(the_group())
    }

    fn data_went(&mut self, category: WmmAccessCategory) {
        self.0.data_went(category);
        self.1.data_went(category);
    }

    fn own_settling(&self, role: VifRole, now: Instant) -> Settling<'_, P::Caps> {
        match role {
            VifRole::Station => self.0.plane.settling(now),
            VifRole::AccessPoint => self.1.plane.settling(now),
        }
    }

    fn own_manner(&self, role: VifRole, record: &Frame) -> Option<Manner> {
        match role {
            VifRole::Station => self.0.own_manner(record),
            VifRole::AccessPoint => self.1.own_manner(record),
        }
    }

    fn kept_back(&self) -> usize {
        // Neither waits for what the other wrote.
        self.0.kept_back().saturating_add(self.1.kept_back())
    }

    fn own_ended(&mut self, ended: OwnEnded, now: Instant) {
        match ended.role {
            VifRole::Station => self.0.own_ended(ended, now),
            VifRole::AccessPoint => self.1.own_ended(ended, now),
        }
    }

    of_the_group!((_station, access_point, group, ..), access_point, group);

    type Addresses = BothAddresses;

    fn addresses(&mut self, addresses: BothAddresses) {
        let (station, access_point, ..) = self;
        station.own = addresses.station;
        access_point.own = addresses.access_point;
    }

    fn drained(&mut self, port: &P) {
        let (station, access_point, ..) = self;
        station.drained(port);
        access_point.drained(port);
    }

    fn tick<N, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        let (station, access_point, ..) = self;
        station.tick(section);
        access_point.tick(section);
    }

    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<PEERS>, Carrying)> {
        let (station, access_point, ..) = self;
        station
            .sender(receiver, transmitter)
            .or_else(|| access_point.sender(receiver, transmitter))
    }

    fn own(&self) -> OwnAddresses {
        let (station, access_point, ..) = self;
        OwnAddresses::Both(BothAddresses {
            station: station.own,
            access_point: access_point.own,
        })
    }

    fn staged<N: Receives<P::Lent, PEERS>, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id, P::Held>,
    ) {
        let own = self.own();
        let (station, access_point, _, commands, lane) = self;
        let view = section.view(&handle);
        commands
            .air
            .heard(view.head, station.names_bss.as_ref(), section.now());
        match own.whose(&view) {
            Some(readers @ (Readers::One(VifRole::Station) | Readers::Both)) => {
                let readers = match access_point.radio.air {
                    Air::Here | Air::Rests => readers,
                    Air::Away => Readers::One(VifRole::Station),
                };
                let others = access_point.agreements.retained();
                receive.staged(section, station.links(), others, (handle, readers))
            }
            Some(Readers::One(VifRole::AccessPoint)) if access_point.radio.air != Air::Away => {
                let view = section.view(&handle);
                if lane.looked_for(&view, access_point.own) == Looked::ForANetwork {
                    section.read(handle);
                    return;
                }
                let others = station.agreements.retained();
                let readers = Readers::One(VifRole::AccessPoint);
                receive.staged(section, access_point.links(), others, (handle, readers))
            }
            Some(_) | None => {
                receive.foreign(section, handle);
            }
        }
    }

    fn ready<N: Receives<P::Lent, PEERS>, C: Told<'id, P::Lent, P::Meta, PEERS>>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        let (station, access_point, ..) = self;
        receive.ready(section, station.links(), access_point.agreements.retained());
        receive.ready(section, access_point.links(), station.agreements.retained());
    }

    fn hole_gives_way(&mut self, now: Instant) {
        let (station, access_point, ..) = self;
        match (station.hole_until(), access_point.hole_until()) {
            (Some(first), Some(second)) if second < first => access_point.hole_gives_way(now),
            (None, Some(_)) => access_point.hole_gives_way(now),
            (Some(_), _) => station.hole_gives_way(now),
            (None, None) => {}
        }
    }

    fn retained(&self) -> Length<STAGING> {
        let (station, access_point, ..) = self;
        both(
            station.agreements.retained(),
            access_point.agreements.retained(),
        )
    }

    fn deadline(&self) -> Option<Instant> {
        let (station, access_point, _, commands, lane) = self;
        let beacon = lane.deadline(access_point);
        let deadlines = [
            station.deadline(),
            access_point.deadline(),
            beacon,
            commands.idles_until(),
        ];
        deadlines.into_iter().flatten().min()
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id>,
    I: Commanding,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Interface for Part<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
{
    type Peer = PeerOf<I, COUNT>;
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Has<Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>>
    for AccessPointParts<'r, 'id, P, Pace, CLIENTS, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
{
    fn part(
        &self,
    ) -> &Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW> {
        &self.0
    }

    fn part_mut(
        &mut self,
    ) -> &mut Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW> {
        &mut self.0
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Has<GroupPeer<'id, GROUPS>>
    for AccessPointParts<'r, 'id, P, Pace, CLIENTS, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
{
    fn part(&self) -> &GroupPeer<'id, GROUPS> {
        &self.1
    }

    fn part_mut(&mut self) -> &mut GroupPeer<'id, GROUPS> {
        &mut self.1
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    A: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Has<GroupPeer<'id, GROUPS>>
    for Both<
        'r,
        'id,
        P,
        Pace,
        CLIENTS,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
        STAGING,
        WINDOW,
        T,
        A,
    >
{
    fn part(&self) -> &GroupPeer<'id, GROUPS> {
        &self.2
    }

    fn part_mut(&mut self) -> &mut GroupPeer<'id, GROUPS> {
        &mut self.2
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    Pace: RateControl,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> HasLane<T, P::Block, P::Caps>
    for StationParts<'r, 'id, P, Pace, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
{
    fn lane(&mut self) -> &mut StationLane<T, P::Block, P::Caps> {
        &mut self.1
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    A: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> HasLane<T, P::Block, P::Caps>
    for Both<
        'r,
        'id,
        P,
        Pace,
        CLIENTS,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
        STAGING,
        WINDOW,
        T,
        A,
    >
{
    fn lane(&mut self) -> &mut StationLane<T, P::Block, P::Caps> {
        &mut self.3
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    Pace: RateControl,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Has<Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>>
    for StationParts<'r, 'id, P, Pace, GROUPS, AGREEMENTS, STAGING, WINDOW, T>
{
    fn part(&self) -> &Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW> {
        &self.0
    }

    fn part_mut(
        &mut self,
    ) -> &mut Part<'r, 'id, P, Station, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW> {
        &mut self.0
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    A: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Has<Part<'r, 'id, P, Station, Pace, 1, STATION_GROUPS, STATION_AGREEMENTS, STAGING, WINDOW>>
    for Both<
        'r,
        'id,
        P,
        Pace,
        CLIENTS,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
        STAGING,
        WINDOW,
        T,
        A,
    >
{
    fn part(
        &self,
    ) -> &Part<'r, 'id, P, Station, Pace, 1, STATION_GROUPS, STATION_AGREEMENTS, STAGING, WINDOW>
    {
        &self.0
    }

    fn part_mut(
        &mut self,
    ) -> &mut Part<'r, 'id, P, Station, Pace, 1, STATION_GROUPS, STATION_AGREEMENTS, STAGING, WINDOW>
    {
        &mut self.0
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id> + TxTypes,
    T,
    A: AccessPointTickets,
    Pace: RateControl,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Has<Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>>
    for Both<
        'r,
        'id,
        P,
        Pace,
        CLIENTS,
        STATION_GROUPS,
        STATION_AGREEMENTS,
        GROUPS,
        AGREEMENTS,
        STAGING,
        WINDOW,
        T,
        A,
    >
{
    fn part(
        &self,
    ) -> &Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW> {
        &self.1
    }

    fn part_mut(
        &mut self,
    ) -> &mut Part<'r, 'id, P, AccessPoint, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW> {
        &mut self.1
    }
}

impl<
    'r,
    'id: 'r,
    P: ReceivePort<'id>,
    I: Commanding,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Part<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
{
    /// How often a frame of `peer`'s goes alone, by its controller's plan as wide as it goes on
    /// `channel`.
    fn transmissions(&self, peer: PeerOf<I, COUNT>, channel: Channel) -> u16 {
        let width = width_on(channel, self.plane.bss().widest);
        self.plane
            .linked(peer)
            .map_or(0, |linked| linked.kept.rates.alone(width).transmissions())
    }

    /// Who sends to the interface.
    pub(super) fn links(
        &mut self,
    ) -> Links<'_, 'r, 'id, I, Pace, P::Caps, P::Held, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
    {
        let Self {
            own,
            plane,
            keys,
            groups,
            agreements,
            rule,
            names_bss,
            ..
        } = self;
        Links {
            senders: Senders {
                at: At {
                    own: *own,
                    rule: rule.is(),
                },
                bss: names_bss.as_ref(),
                plane,
                keys,
                groups,
            },
            agreements,
        }
    }

    /// Its own address, as a round reads it.
    pub(super) const fn at(&self) -> At {
        At {
            own: self.own,
            rule: self.rule.is(),
        }
    }

    /// The peer whose frame from `transmitter` to `receiver` is, and whether its link
    /// carries; `None` for one of no link of the interface.
    fn sender<const PEERS: usize>(
        &self,
        receiver: Eui48,
        transmitter: Eui48,
    ) -> Option<(Peer<PEERS>, Carrying)> {
        if !self.at().addressed::<I>(receiver) {
            return None;
        }
        let (peer, linked) = self.plane.at(transmitter)?;
        Some((peer.peer(), linked.kept.carriage.is()))
    }

    /// When the wait for the oldest hole of its agreements ends.
    fn hole_until(&self) -> Option<Instant> {
        self.agreements.hole_until()
    }

    /// The first deadline of what waits by the clock.
    fn deadline(&self) -> Option<Instant> {
        let says = match self.says {
            Says::Yet(_, SaysHow { until, .. }) => Some(until),
            Says::Nothing | Says::Written | Says::Ended(_) => None,
        };
        let given = self.given.lines().iter().filter_map(Line::until);
        let of_link = |(_, linked): (_, &Linked<Kept<Pace>>)| {
            let query = match linked.kept.query {
                Query::Waits(_, SaysHow { until, .. }) => Some(until),
                Query::Nothing | Query::Written(..) | Query::Ended(_) => None,
            };
            let idle = match linked.kept.watch {
                Watch::Out { idle, .. } => idle,
                Watch::Nothing | Watch::Says(_) => None,
            };
            query.into_iter().chain(idle)
        };
        #[cfg(test)]
        assert!(
            self.linked_of(self.times()).flat_map(of_link).min()
                == self.plane.each().flat_map(of_link).min()
        );
        let peers = self.linked_of(self.times()).flat_map(of_link);
        let quiet = self.plane.quiet_until();
        [
            self.agreements.deadline(),
            self.written.until(),
            says,
            quiet,
        ]
        .into_iter()
        .flatten()
        .chain(given)
        .chain(peers)
        .min()
    }

    /// The oldest hole of its agreements gives way.
    fn hole_gives_way(&mut self, now: Instant) {
        self.agreements.hole_gives_way(now, &mut ());
    }

    /// A round began: its agreements' waits.
    fn tick<N, C, const PEERS: usize>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>)
    where
        P: DataPlanePort<'id>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
    {
        self.links().tick(section);
    }

    /// End `peer`'s link: what waits of it is withdrawn, and what it began in fragments goes on with
    /// nothing. A chain on the air settles at its end, its frames leaving without a lesson.
    pub(super) fn ends_link<
        E: EventSink<DataEvent>,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        peer: PeerOf<I, COUNT>,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        if let Some(link) = self.plane.link_of(peer) {
            receive.forget_fragments(self.own.get(), link.ends.receiver());
        }
        self.plane.stop(peer, port, events);
        // It was this network's, of a station the only one.
        self.plane.quiet_is(None);
        for tid in WmmUserPriority::ALL {
            self.withdrawn(peer.queue(tid));
        }
    }

    /// See [`Parts::stops`].
    fn stops<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        receive: &mut Receive<'_, 'id, P::Held, STAGING>,
        port: &mut P,
        now: Instant,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        withdraw_own::<I, _, PEERS, _, _>(port);
        self.own_withdrawn();
        receive.stop(port, self.links(), now);
    }

    /// See [`Parts::rests`].
    fn rests<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        stopped: &Stopped<'id>,
        port: &mut P,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        withdraw_own::<I, _, PEERS, _, _>(port);
        for at in Index::every() {
            self.keys.change(at).rest(stopped);
        }
        for group in &mut self.groups {
            group.rest(stopped);
        }
        self.agreements.rest(stopped);
        self.rule.rest(stopped);
        // It starts on its channel, for everybody.
        self.radio.air = Air::Here;
        self.names_bss = None;
        I::rests(&mut self.clock, stopped);
        self.rest_lines();
        self.plane.rest();
    }

    /// The names over the radio of the peers that have a link.
    fn links_now<const PEERS: usize>(&self) -> PeerSet<PEERS> {
        PeerOf::<I, COUNT>::names(self.plane.linked_peers())
    }

    /// The peers at whom a pass looks: of each other peer [`Self::finds_plain`] says what is so, and a walk
    /// that asks for anything else leaves it out. It decides nothing ([`PeerTable`]).
    pub(super) fn looks(&self) -> PeerSet<COUNT> {
        if self.says != Says::Nothing {
            return PeerSet::ALL;
        }
        let owed = self.agreements.looks();
        self.plane.looks().or(self.keys.looks()).or(owed)
    }

    /// Those who may have a time, or whose watch may have something to say: [`Self::looks`], and who has a time alone.
    pub(super) fn times(&self) -> PeerSet<COUNT> {
        self.looks().or(self.plane.timed())
    }

    /// The linked peers that a pass does not look at: the tests ask them what it does not.
    #[cfg(test)]
    fn left_out(&self) -> impl Iterator<Item = PeerOf<I, COUNT>> {
        let looks = self.looks();
        self.plane
            .links()
            .filter(move |peer| !looks.has(peer.index()))
    }

    /// Those of `peers` that are linked, in their order.
    fn linked_of(
        &self,
        peers: PeerSet<COUNT>,
    ) -> impl Iterator<Item = (PeerOf<I, COUNT>, &Linked<Kept<Pace>>)> {
        let peers = peers.each().map(PeerOf::of_index);
        peers.filter_map(|peer| Some((peer, self.plane.linked(peer)?)))
    }

    /// Look at those that were changed: one of three is so of each ([`Found`]).
    ///
    /// - **Plain**: it has no link, or it carries and listens, no write of its key waits, it is owed nothing and asked
    ///   nothing, no number of it is waited for, and its watch has neither a time nor anything to say. No walk asks it.
    /// - **Timed**: the same, but that its watch has a time. The first deadline and the watch ask it ([`Self::times`]).
    /// - **Other**: every walk asks it ([`Self::looks`]).
    fn finds_plain(&mut self) {
        self.plane.find(|linked| {
            let kept = &linked.kept;
            let plain = kept.carriage == Carriage::Carrying
                && kept.sleep == Sleep::Awake
                && kept.query == Query::Nothing
                && !matches!(linked.numbers.hold(), Hold::Draining(_))
                && linked.bar_owed().is_none();
            match kept.watch {
                _ if !plain => Found::Other,
                Watch::Nothing => Found::Plain,
                Watch::Out { of, .. } if linked.wants().both(of) != Priorities::EMPTY => {
                    Found::Other
                }
                Watch::Out { idle: None, .. } => Found::Plain,
                Watch::Out { idle: Some(_), .. } => Found::Timed,
                Watch::Says(_) => Found::Other,
            }
        });
        self.keys.find(|key| match key.is() {
            KeyIs::Writing => Found::Other,
            KeyIs::Empty | KeyIs::Installed => Found::Plain,
        });
        self.agreements.finds_plain();
    }

    /// [`Self::looks`] by the names over the radio.
    fn looks_now<const PEERS: usize>(&self) -> PeerSet<PEERS> {
        PeerOf::<I, COUNT>::names(self.looks())
    }

    /// The names over the radio of the plain peers whose data goes ([`Self::goes`]).
    fn plain_go<const PEERS: usize>(&self) -> PeerSet<PEERS> {
        if self.radio.air != Air::Here || self.plane.is_quiet() {
            return PeerSet::EMPTY;
        }
        PeerOf::<I, COUNT>::names(self.plane.linked_peers().less(self.looks()))
    }

    /// The names over the radio of the peers of whose key a write may wait.
    fn key_writes<const PEERS: usize>(&self) -> PeerSet<PEERS> {
        PeerOf::<I, COUNT>::names(self.writes)
    }

    /// Whether `peer` listens; a peer without a link does.
    pub(super) fn sleep(&self, peer: PeerOf<I, COUNT>) -> Sleep {
        self.plane
            .linked(peer)
            .map_or(Sleep::Awake, |linked| linked.kept.sleep)
    }

    /// Whether the data of `peer`, a client, goes, and it sleeps: what waits for it is told in the
    /// TIM.
    pub(super) fn sleeps(&self, peer: PeerOf<I, COUNT>) -> bool {
        let goes =
            |kept: &Kept<Pace>| kept.carriage == Carriage::Carrying && kept.sleep != Sleep::Awake;
        self.plane
            .linked(peer)
            .is_some_and(|linked| goes(&linked.kept))
    }

    /// Whether what its controller gives for `peer` is kept: its data goes, it sleeps, and the network does not close.
    fn keeps_for(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.keeps == Keeps::ForSleepers && self.sleeps(peer)
    }

    /// Whether a management frame of the controller's for `peer` waits now: until the client wakes, polls or comes back.
    pub(super) fn waits_for(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.keeps_for(peer)
            && matches!(
                self.sleep(peer),
                Sleep::Asleep { poll, letter, .. }
                    if poll != Retrieval::Owed && letter != Letter::Goes
            )
    }

    /// Whether one waits for `peer`, as [`Self::is_kept`] said.
    pub(super) fn given_waits(&self, peer: PeerOf<I, COUNT>) -> bool {
        let linked = self.plane.linked(peer);
        linked.is_some_and(|linked| linked.kept.given_waits())
    }

    /// Whether one waits for anybody.
    pub(super) fn keeps_any(&self) -> bool {
        self.linked_of(self.looks())
            .any(|(_, linked)| linked.kept.given_waits())
    }

    /// One for `peer` is kept, and the beacon says so.
    pub(super) fn is_kept(&mut self, peer: PeerOf<I, COUNT>) {
        if let Some(linked) = self.plane.linked_mut(peer)
            && let Sleep::Asleep { letter, .. } = &mut linked.kept.sleep
        {
            *letter = Letter::Waits;
        }
    }

    /// The one that was kept for `peer` goes, if one was, and answers the poll that there may be.
    pub(super) fn is_given(&mut self, peer: PeerOf<I, COUNT>) {
        if let Some(linked) = self.plane.linked_mut(peer)
            && let Sleep::Asleep {
                poll,
                letter: letter @ Letter::Waits,
                ..
            } = &mut linked.kept.sleep
        {
            *letter = Letter::Nothing;
            if *poll == Retrieval::Owed {
                *poll = Retrieval::Nothing;
            }
        }
    }

    /// When `peer`, a client, was last heard, while it is linked.
    pub(super) fn last_heard(&self, peer: PeerOf<I, COUNT>) -> Option<LastHeard> {
        let kept = &self.plane.linked(peer)?.kept;
        Some(LastHeard {
            frame: kept.heard,
            verified: kept.verified,
        })
    }

    /// Whether a client whose data goes sleeps.
    pub(super) fn sleeper(&self) -> Sleeper {
        let sleeps = |(_, linked): (_, &Linked<Kept<Pace>>)| {
            linked.kept.carriage == Carriage::Carrying && linked.kept.sleep != Sleep::Awake
        };
        #[cfg(test)]
        assert_eq!(
            self.linked_of(self.looks()).any(sleeps),
            self.plane.each().any(sleeps)
        );
        let sleeps = self.linked_of(self.looks()).any(sleeps);
        if sleeps { Sleeper::One } else { Sleeper::None }
    }

    /// The poll of `peer`; `None` of one that listens.
    fn poll(&self, peer: PeerOf<I, COUNT>) -> Option<Retrieval> {
        match self.plane.linked(peer)?.kept.sleep {
            Sleep::Asleep { poll, .. } => Some(poll),
            Sleep::Awake => None,
        }
    }

    /// The poll of `peer` is `next` ([`Kept::poll_is`]).
    fn poll_is(&mut self, peer: PeerOf<I, COUNT>, next: Retrieval) {
        if let Some(linked) = self.plane.linked_mut(peer) {
            linked.kept.poll_is(next);
        }
    }

    /// What a settlement of `queue` reads of its link, when `record` is of it
    /// ([`DataPlane::current`]). A client that sleeps was sent the answer to its poll, which it
    /// listens for, or a chain that it fell asleep under.
    fn current(&self, queue: QueueOf<I, COUNT>, record: &Frame) -> Option<Holds> {
        let holds = self.plane.current(queue, record)?;
        let miss = match self.sleep(queue.peer()) {
            Sleep::Asleep { poll, .. } if poll != Retrieval::Sent(queue.tid()) => Miss::Excused,
            Sleep::Awake | Sleep::Asleep { .. } => Miss::Counts,
        };
        let manner = match record.what {
            What::Own(id, _) => self.given(id).map(|lying| lying.manner),
            What::Msdu(_) => None,
        };
        Some(Holds {
            miss,
            manner,
            ..holds
        })
    }

    /// Whether the station is silent on its BSS's channel ([`HeldFor::Silence`]). An access point never
    /// is so by a link.
    fn is_silent(&self) -> bool {
        I::ROLE == VifRole::Station
            && self
                .plane
                .each()
                .any(|(_, linked)| linked.kept.carriage.is_silent())
    }

    /// Whether a frame that goes so waits, over a port that runs on the channel `on`. Of a station that
    /// is silent one goes on another channel alone, for which the radio left.
    fn stays(&self, goes: LiesFor, on: Channel) -> bool {
        let elsewhere =
            self.radio.air == Air::Away && matches!(goes, LiesFor::Order(FrameGoes::On(_)));
        !self.radio.lets(goes, on) || (self.is_silent() && !elsewhere)
    }

    /// The radio is where it left for by `leaves`, on its `stay`, at `now`. A station that moved for good
    /// is silent there until it hears its access point: nothing should go to one whose presence is not
    /// known (IEEE Std 802.11-2024, 11.8.8.2). Behind a wider channel of the same primary it is: it was heard there.
    fn station_is(&mut self, leaves: Option<&Leaves>, stay: Stay, now: Instant) {
        self.radio = Radio {
            air: air_of_the_station(leaves),
            stay,
        };
        if let Some(Leaves::Home | Leaves::Bss(_)) = leaves
            && let Some(linked) = self.plane.linked_mut(PeerOf::of_index(Index::residue(0)))
        {
            linked.kept.carriage.is_silenced(Silence::Unheard, now);
        }
    }

    /// Since when `peer`'s data waits.
    fn waits_since(&self, peer: PeerOf<I, COUNT>) -> Option<Instant> {
        let kept = &self.plane.linked(peer)?.kept;
        match (kept.carriage, kept.sleep) {
            (Carriage::Held { since, .. }, Sleep::Awake) => Some(since),
            (Carriage::Held { since, .. }, Sleep::Asleep { since: slept, .. }) => {
                Some(since.min(slept))
            }
            (Carriage::Carrying, Sleep::Asleep { since, .. }) => Some(since),
            (Carriage::Carrying, Sleep::Awake) => None,
        }
    }

    /// What of `peer`'s data goes: nothing without a link, of one that is held, or while a
    /// write of its key waits for the air; nothing while the radio is elsewhere or its network silent.
    fn goes(&self, peer: PeerOf<I, COUNT>) -> Goes {
        if self.plane.is_quiet() {
            return Goes::Nothing;
        }
        let key = self.keys.place(peer.index()).is();
        let linked = self.plane.linked(peer);
        match linked.and_then(|linked| linked.kept.passes(self.radio.air, key)) {
            None => Goes::Nothing,
            Some(Sleep::Awake) => Goes::All,
            Some(Sleep::Asleep { poll, .. }) => match poll {
                Retrieval::Nothing => Goes::Nothing,
                // A reply goes before the data: it says how that is numbered.
                Retrieval::Owed if self.sealed(peer) && self.replies(peer) => Goes::Reply,
                Retrieval::Owed => Goes::Next,
                Retrieval::Sent(tid) => Goes::Again(tid),
                Retrieval::Empty | Retrieval::Reply => Goes::Reply,
            },
        }
    }

    /// Whether a management frame to `peer` can go: its link seals none, or its key is there.
    fn sealed(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.plane.link_of(peer).is_some_and(|link| {
            link.management == FrameProtection::Unprotected
                || self.keys.place(peer.index()).is() == KeyIs::Installed
        })
    }

    /// Where the question to `peer` stands.
    pub(super) fn query(&self, peer: PeerOf<I, COUNT>) -> Query {
        self.plane
            .linked(peer)
            .map_or(Query::Nothing, |linked| linked.kept.query)
    }

    /// The question to `peer` is `next` now.
    pub(super) fn query_is(&mut self, peer: PeerOf<I, COUNT>, next: Query) {
        if let Some(linked) = self.plane.linked_mut(peer) {
            linked.kept.query = next;
        }
    }

    /// What the interface wrote for `peer` that waits and that a poll brings: a reply of a receive
    /// agreement, the SA Query Request, or the Null of a poll that found nothing.
    fn laid_answer(&self, peer: PeerOf<I, COUNT>) -> Option<&Lying> {
        self.written.lies().filter(|lying| {
            lying.waits()
                && matches!(
                    lying.id.kind,
                    OwnKind::Response(_)
                        | OwnKind::Delba(_)
                        | OwnKind::Ends(_)
                        | OwnKind::Query
                        | OwnKind::Empty
                )
                && self
                    .plane
                    .of_serial(lying.link)
                    .is_some_and(|(whose, _)| whose == peer)
        })
    }

    /// Whether the interface has something to say itself: a reply, a question or a frame of its controller's to one of its
    /// peers, or the word where its station is.
    fn says_something(&self) -> bool {
        matches!(self.says, Says::Yet(..) | Says::Written)
            || PeerOf::<I, COUNT>::every()
                .any(|peer| self.replies(peer) || matches!(self.query(peer), Query::Waits(..)))
    }

    /// Whether a reply of a receive agreement or our SA Query Request waits for `peer`, owed or
    /// laid.
    fn replies(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.laid_answer(peer)
            .is_some_and(|lying| lying.id.kind != OwnKind::Empty)
            || self.owes_reply(peer)
    }

    /// Whether one of them is owed to `peer`, or a management frame of the controller's waits for it.
    fn owes_reply(&self, peer: PeerOf<I, COUNT>) -> bool {
        self.agreements.owes_reply(peer.index())
            || self.given_waits(peer)
            || matches!(
                self.query(peer),
                Query::Waits(Question::Association(_) | Question::Ends(_), _)
            )
    }

    /// The same, as a beacon says it of a client that sleeps.
    fn reply_waits(&self, peer: PeerOf<I, COUNT>) -> BufferedTraffic {
        if self.replies(peer) {
            BufferedTraffic::Buffered
        } else {
            BufferedTraffic::Clear
        }
    }

    /// A chain of `category`'s data went.
    fn data_went(&mut self, category: WmmAccessCategory) {
        self.written.passed(category);
        for given in self.given.lines_mut() {
            given.passed(category);
        }
    }

    /// Whether `queue`'s intake waits for a number the controller names, or for the request that is
    /// written next.
    fn named(&self, queue: QueueOf<I, COUNT>) -> bool {
        let linked = self.plane.linked(queue.peer());
        linked.is_some_and(|linked| linked.numbers.hold().tid() == Some(queue.tid()))
            || self
                .empties(queue.peer())
                .is_some_and(|ask| ask.tid == queue.tid())
    }

    /// The request to `peer` that may go now, and whose TID empties for it. Before that, as of a client
    /// that sleeps, the TID's data goes.
    fn empties(&self, peer: PeerOf<I, COUNT>) -> Option<AgreementAsk> {
        match self.query(peer) {
            Query::Waits(Question::Agreement(ask), _)
                if self.goes(peer) == Goes::All && self.sealed(peer) =>
            {
                Some(ask)
            }
            Query::Waits(..) | Query::Nothing | Query::Written(..) | Query::Ended(_) => None,
        }
    }

    /// Whether `peer` has anything to say to its controller that watches it, at `now`: an agreement
    /// that was idle for too long, or a TID without one whose data was laid, while a request may go.
    ///
    /// Once a pass: the sets are compared, and the agreements are read only as the first of them may
    /// have been idle for too long.
    pub(super) fn watched(&mut self, peer: PeerOf<I, COUNT>, now: Instant) {
        // To change it is to have it looked at again: it is read first.
        if let Some(next) = self.watch_next(peer, now)
            && let Some(linked) = self.plane.linked_mut(peer)
        {
            linked.kept.watch = next;
        }
    }

    /// What the watch of `peer` is at `now`, where it is another than it was.
    fn watch_next(&self, peer: PeerOf<I, COUNT>, now: Instant) -> Option<Watch> {
        let linked = self.plane.linked(peer)?;
        let goes = || self.goes(peer) == Goes::All && self.sealed(peer);
        let Watch::Out { of, idle } = linked.kept.watch else {
            return None;
        };
        let over = match idle {
            Some(until) if until <= now => linked.idle(of, now),
            Some(_) | None => Priorities::EMPTY,
        };
        let wants = linked.wants().both(of);
        if over != Priorities::EMPTY {
            Some(Watch::Says(Watched::Idle(over)))
        } else if wants != Priorities::EMPTY && goes() {
            Some(Watch::Says(Watched::Wants(wants)))
        } else if idle.is_some_and(|until| until <= now) {
            let idle = linked.idle_until(of);
            Some(Watch::Out { of, idle })
        } else {
            None
        }
    }

    /// Whoever is not among [`Self::times`] has nothing to say at `now`.
    #[cfg(test)]
    pub(super) fn watched_all(&self, now: Instant) {
        let times = self.times();
        for peer in self.plane.links().filter(|peer| !times.has(peer.index())) {
            assert!(
                self.watch_next(peer, now).is_none(),
                "{peer:?} was not looked at"
            );
        }
    }

    /// What the question to `peer` came to, where `data` is so; `None` while it is under way.
    pub(super) fn question_end(&self, peer: PeerOf<I, COUNT>, data: Data) -> Option<FrameEnd> {
        match (self.query(peer), data) {
            (Query::Ended(fate), _) => Some(fate.into()),
            (Query::Waits(..) | Query::Written(..), _) => None,
            // Its link ended, or there was none.
            (Query::Nothing, Data::Flowing) => Some(FrameEnd::NotSent(Unsent::NoLink)),
            (Query::Nothing, Data::Stopped | Data::Rested) => {
                Some(FrameEnd::NotSent(Unsent::Stopped))
            }
        }
    }

    /// The controller watches the TIDs `of` of `peer`.
    pub(super) fn watch(&mut self, peer: PeerOf<I, COUNT>, of: Priorities) {
        if let Some(linked) = self.plane.linked_mut(peer) {
            let idle = linked.idle_until(of);
            linked.kept.watch = Watch::Out { of, idle };
        }
    }

    /// What the watch of `peer` says, where `data` is so: nothing yet, or its end.
    pub(super) fn says_watched(&self, peer: PeerOf<I, COUNT>, data: Data) -> Option<Watched> {
        match (
            self.plane.linked(peer).map(|linked| linked.kept.watch),
            data,
        ) {
            (Some(Watch::Says(what)), Data::Flowing) => Some(what),
            (Some(Watch::Out { .. }), Data::Flowing) => None,
            (Some(_), Data::Stopped | Data::Rested) | (Some(Watch::Nothing) | None, _) => {
                Some(Watched::Over)
            }
        }
    }

    /// Whether `queue` is one that buffers are granted for: its TID is not named, the interface has
    /// its receive rule, a protected link has its key, and no answer to its client's poll is on its way.
    fn takes_grants(&self, queue: QueueOf<I, COUNT>) -> bool {
        let peer = queue.peer();
        // A TID that is named is lent nothing: its list empties.
        let keyed = self.plane.link_of(peer).is_some()
            && match (self.rule.is(), self.rule.is().protection()) {
                (RuleIs::Off, _) => false,
                (RuleIs::Set(_), LinkProtection::Open) => true,
                (RuleIs::Set(_), LinkProtection::Ccmp) => {
                    self.keys.place(peer.index()).is() == KeyIs::Installed
                }
            };
        !self.named(queue) && keyed && !matches!(self.goes(peer), Goes::Again(_) | Goes::Reply)
    }

    /// What `peer` is owed next: a reply of a receive agreement, or a BlockAckReq. Nothing while
    /// its link is held, its key is being written or the client sleeps: what the interface writes
    /// rests with the link. A client that sleeps and polled is given a reply, one a poll: an Action
    /// frame is kept for it as an MSDU is (IEEE Std 802.11-2024, 11.2.2). A BlockAckReq is not, and
    /// a request for an agreement serves nobody that sleeps: both wait for its waking. A link that protects its management frames has a key for a reply, or it
    /// waits for one.
    ///
    /// First of all what the station says of its sleep, which goes on a link that rests: that it
    /// sleeps behind everything that left before, since a frame behind it would say that it does
    /// not (IEEE Std 802.11-2024, 11.2.3.2). Then the request for an agreement whose TID has
    /// nothing in the port. `emptied` says it of a TID, and `air` what is on the air.
    fn owes(
        &self,
        peer: PeerOf<I, COUNT>,
        emptied: impl Fn(QueueOf<I, COUNT>) -> bool,
        air: impl Fn() -> OnAir,
    ) -> Option<Owed> {
        self.plane.link_of(peer)?;
        match self.says {
            Says::Yet(StaPowerManagement::Active, _) => {
                return Some(Owed::Null(StaPowerManagement::Active));
            }
            Says::Yet(StaPowerManagement::PowerSave, _) if air() == OnAir::Nothing => {
                return Some(Owed::Null(StaPowerManagement::PowerSave));
            }
            Says::Yet(StaPowerManagement::PowerSave, _)
            | Says::Nothing
            | Says::Written
            | Says::Ended(_) => {}
        }
        // Nothing is owed to most peers most of the time: whom, each says by itself.
        let bar = self.plane.bar_owed(peer);
        let owed = bar.is_some()
            || self.agreements.owes_reply(peer.index())
            || matches!(self.query(peer), Query::Waits(..))
            || self.poll(peer) == Some(Retrieval::Empty);
        if !owed {
            return None;
        }
        let goes = self.goes(peer);
        let sealed = self.sealed(peer);
        let mut replies = self.agreements.replies(peer.index());
        let reply = replies
            .next()
            .map(|(lane, reply)| Owed::Reply(lane.tid, reply))
            .or_else(|| match self.query(peer) {
                Query::Waits(Question::Association(transaction), _) => {
                    Some(Owed::Query(transaction))
                }
                Query::Waits(Question::Ends(delba), _) => Some(Owed::Ends(delba)),
                // Below: it waits for its TID.
                Query::Waits(Question::Agreement(_), _)
                | Query::Nothing
                | Query::Written(..)
                | Query::Ended(_) => None,
            })
            .filter(|_| sealed);
        match goes {
            Goes::All => {}
            // The poll brings one frame, and the controller's is the one.
            Goes::Reply if self.given_waits(peer) && self.poll(peer) == Some(Retrieval::Owed) => {
                return None;
            }
            Goes::Reply => {
                // A reply that came meanwhile answers the poll as well.
                let empty = self.poll(peer) == Some(Retrieval::Empty);
                return reply.or(empty.then_some(Owed::Empty));
            }
            Goes::Nothing | Goes::Next | Goes::Again(_) | Goes::Ahead | Goes::First => return None,
        }
        if let Some(ask) = self.empties(peer)
            && emptied(peer.queue(ask.tid))
            && let Some(first) = self.plane.linked(peer)?.numbers.next(ask.tid)
        {
            return Some(Owed::Ask(ask, first));
        }
        if reply.is_some() {
            return reply;
        }
        let (tid, head) = bar?;
        Some(Owed::Request(tid, head))
    }

    /// Write what a peer is owed, when nothing that was written before is in the port: the peers
    /// take turns behind the last that had one.
    fn write_own<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        now: Instant,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        self.look(port, now);
        if !self.written.is_empty() {
            return;
        }
        let last = self.served.index().get();
        let peers = || self.linked_of(self.looks()).map(|(peer, _)| peer);
        let behind = peers().filter(|peer| peer.index().get() > last);
        let before = peers().filter(|peer| peer.index().get() <= last);
        #[cfg(test)]
        for peer in self.left_out() {
            let owed = self.owes(peer, |_| true, || OnAir::Nothing);
            assert!(owed.is_none(), "{peer:?} was not looked at");
        }
        let next = behind.chain(before).find_map(|peer| {
            Some((
                peer,
                self.owes(
                    peer,
                    |queue| empty(port, queue.id::<PEERS>()),
                    || on_air(port, I::ROLE, peer.peer::<PEERS>()),
                )?,
            ))
        });
        if let Some((peer, owed)) = next {
            self.write_owed(port, peer, owed, now);
        }
    }

    /// Write `owed` for `peer`: rare beside the looks that find nothing owed, and apart from their
    /// path.
    #[cold]
    #[inline(never)]
    fn write_owed<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        peer: PeerOf<I, COUNT>,
        owed: Owed,
        now: Instant,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let query = self.query(peer);
        let key = self.keys.change(peer.index());
        let key = (key.at(), key.transmit());
        let (kind, category) = owed.kind();
        let id = self.names.next(kind);
        let bss = self.plane.bss();
        let mut manner = own::manner(kind, bss.own);
        if let (Owed::Null(_), Says::Yet(_, SaysHow { plan, until })) = (&owed, self.says) {
            (manner.plan, manner.until) = (Single::Acked(plan), Some(until));
        }
        if let (Owed::Query(_) | Owed::Ask(..) | Owed::Ends(_), Query::Waits(_, how)) =
            (&owed, query)
        {
            (manner.plan, manner.until) = (Single::Acked(how.plan), Some(how.until));
        }
        let Some((linked, own)) = self.plane.numbered(peer) else {
            return;
        };
        let link = linked.serial();
        let written = linked.write_own::<I, _, _, _, _>(port, (id, &owed), own, now, key);
        // What was not written is owed still, and is tried with the next intake.
        if written != Ok(()) {
            return;
        }
        self.served = peer;
        self.names.laid(id);
        self.written.laid(
            id,
            Lane::Own(OwnList::Home(TxContender::Category(category))),
            link,
            manner,
        );
        match owed {
            Owed::Reply(tid, _) => self.agreements.written(RxLane {
                peer: peer.index(),
                tid,
            }),
            Owed::Request(tid, _) => linked.bar_written(tid),
            Owed::Empty => {}
            Owed::Null(_) => self.says = Says::Written,
            Owed::Query(_) | Owed::Ends(_) => linked.kept.question_written(),
            Owed::Ask(ask, first) => {
                linked.kept.question_written();
                if let Some(tids) = linked.numbers.tids_mut() {
                    tids.hold = Hold::Named(ask.tid, first);
                }
            }
        }
    }

    /// Whether what `lying` was written for stands, and its link's data goes: on a link that rests
    /// a frame of the engine's own is owed and does not lie, so that the controller's, which go
    /// there, and the other peers' pass it.
    fn stands(&self, lying: &Lying) -> bool {
        let Some((peer, linked)) = self.plane.of_serial(lying.link) else {
            return false;
        };
        let needed = match lying.id.kind {
            OwnKind::Response(tid) | OwnKind::Delba(tid) => self.agreements.lies(RxLane {
                peer: peer.index(),
                tid,
            }),
            OwnKind::Request(tid) => tid.select(&linked.link.windows).is_some(),
            OwnKind::Null(_) => return true,
            OwnKind::Ask(_)
            | OwnKind::Ends(_)
            | OwnKind::Query
            | OwnKind::Empty
            | OwnKind::Given => true,
        };
        let goes = match lying.id.kind {
            // A poll brings it, and again after a miss.
            OwnKind::Response(_) | OwnKind::Delba(_) | OwnKind::Ends(_) | OwnKind::Query => {
                matches!(self.goes(peer), Goes::All | Goes::Reply)
            }
            // Of a client that woke nobody needs it.
            OwnKind::Empty => self.goes(peer) == Goes::Reply,
            OwnKind::Request(_) | OwnKind::Ask(_) | OwnKind::Null(_) | OwnKind::Given => {
                self.goes(peer) == Goes::All
            }
        };
        needed && goes
    }

    /// The interface's lines.
    fn lines(&self) -> impl Iterator<Item = &Line> + Clone {
        core::iter::once(&self.written).chain(self.given.lines())
    }

    /// The controller's frame that `id` names, while it lies in the port.
    fn given(&self, id: OwnId) -> Option<&Lying> {
        self.given.lines().iter().find_map(|line| line.of(id))
    }

    /// Look at the lines: a frame that is over, that is needed no more or whose link ended or
    /// rests, leaves the port, behind a shut gate too. The controller's goes on a link that rests,
    /// and ends by its time whatever the engine's own before it waits for.
    pub(super) fn look<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        now: Instant,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        if !self.lines().all(Line::is_empty) {
            self.look_at_lines(port, now);
        }
        for peer in self.looks().each().map(PeerOf::of_index) {
            if let Query::Waits(_, SaysHow { until, .. }) = self.query(peer)
                && until <= now
            {
                self.query_is(peer, Query::Ended(Fate::Unsent));
            }
        }
        let first = self.plane.linked(PeerOf::of_index(Index::residue(0)));
        if let Says::Yet(_, SaysHow { until, .. }) = self.says
            && (until <= now || first.is_none())
        {
            self.says = Says::Ended(Fate::Unsent);
        }
    }

    /// [`Self::look`], at the lines alone: an empty one has nothing to look at.
    fn look_at_lines<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        now: Instant,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let stands = self.written.lies().is_some_and(|lying| self.stands(lying));
        self.written.look(now, |_| stands);
        let plane = &self.plane;
        let radio = self.radio;
        let holds = |lying: &Lying| {
            let link = lying.link;
            let linked = link == LinkSerial::BEFORE_ANY || plane.of_serial(link).is_some();
            linked && !radio.is_over(lying.manner.goes)
        };
        for given in self.given.lines_mut() {
            given.look(now, holds);
            self.written.gives_way(given);
        }
        // One of each line, whichever is before the others.
        for _ in 0..=LINES {
            let leaves = self.lines().find_map(|line| line.leaves(self.lines()));
            let Some(list) = leaves else {
                break;
            };
            match port.withdraw(TxList::Own(I::ROLE, list)) {
                Some(record) => self.own_came(own::left(&record)),
                None => break,
            }
        }
        // Behind another of the controller's.
        for given in self.given.lines_mut() {
            given.given_up();
        }
        self.ends_behind(port);
    }

    /// The controller's frame among the data of a TID ends as it is over, whatever that data waits
    /// for: a link that is held, a shut gate or the air. Alone there it leaves the port. Behind
    /// data it is given up, since a list is withdrawn from its head: its record has no line any
    /// more, and leaves unsent as it comes to the head.
    fn ends_behind<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        for at in Index::<LINES>::every().take(I::Given::COUNT) {
            let Some((peer, tid)) = self.given.at(at).over_behind() else {
                continue;
            };
            let queue = Self::peer_at(peer).queue(tid);
            let list = queue.id::<PEERS>().list();
            if port.queue(list).laid.get() == 1
                && let Some(record) = port.withdraw(list)
            {
                if let Some(linked) = self.plane.linked_mut(queue.peer()) {
                    linked.gave_up(tid, record.sequence);
                }
                self.own_came(own::left(&record));
            } else {
                self.given.at_mut(at).rest();
            }
        }
    }

    /// What waited in the interface's own lists was withdrawn.
    pub(super) fn own_withdrawn(&mut self) {
        for list in OwnList::every() {
            self.written.withdrawn(Lane::Own(list));
            for given in self.given.lines_mut() {
                given.withdrawn(Lane::Own(list));
            }
        }
        self.wrote();
    }

    /// What waited behind the data of `queue` was withdrawn.
    pub(super) fn withdrawn(&mut self, queue: QueueOf<I, COUNT>) {
        for given in self.given.lines_mut() {
            given.withdrawn(Lane::Tid(Self::place_of(queue.peer()), queue.tid()));
        }
    }

    /// The place of `peer`, as a lane names it.
    pub(super) fn place_of(peer: PeerOf<I, COUNT>) -> PeerAt {
        peer.index().widen()
    }

    /// The peer at `at`, which [`Self::place_of`] gave.
    fn peer_at(at: PeerAt) -> PeerOf<I, COUNT> {
        PeerOf::of_index(Index::residue(at.get()))
    }

    /// The radio stopped, and the port holds nothing of the lines any more.
    pub(super) fn rest_lines(&mut self) {
        self.written.rest();
        self.wrote();
        for given in self.given.lines_mut() {
            given.rest();
        }
        if let Says::Yet(..) = self.says {
            self.says = Says::Ended(Fate::Unsent);
        }
    }

    /// The port's list of a frame that lies in `lane`.
    pub(super) fn list<const PEERS: usize>(lane: Lane) -> TxList<PEERS> {
        match lane {
            Lane::Own(list) => TxList::Own(I::ROLE, list),
            Lane::Tid(peer, tid) => Self::peer_at(peer).queue(tid).id().list(),
        }
    }

    /// The queues behind whose data a frame of the controller's waits.
    fn given_queues<const PEERS: usize>(&self, into: &mut QueueSet<PEERS>) {
        for lane in self.given.lines().iter().filter_map(Line::waits) {
            if let Lane::Tid(peer, tid) = lane {
                into.insert(Self::peer_at(peer).queue(tid).id());
            }
        }
    }

    /// Those of them that go whether their data does: on a link that is held, but not while a key of their peer is being
    /// written. Of a client that sleeps none: the frame is an MSDU, which is kept for it as its data is, the beacon says
    /// so, and a poll or the waking brings it (IEEE Std 802.11-2024, 11.2.3.6).
    fn gives<const PEERS: usize>(&self, into: &mut QueueSet<PEERS>) {
        if self.radio.air != Air::Here || self.is_silent() || self.plane.is_quiet() {
            return;
        }
        for lane in self.given.lines().iter().filter_map(Line::waits) {
            if let Lane::Tid(peer, tid) = lane {
                let peer = Self::peer_at(peer);
                if self.keys.place(peer.index()).is() != KeyIs::Writing && !self.keeps_for(peer) {
                    into.insert(peer.queue(tid).id());
                }
            }
        }
    }

    /// The controller's frame behind the data of `queue`, as it goes on the channel of `on`.
    fn goes_behind<'c>(
        &self,
        on: &OnChannel<'c, P::Caps>,
        queue: QueueOf<I, COUNT>,
    ) -> Option<Given<'c, P::Caps>> {
        let lane = Lane::Tid(Self::place_of(queue.peer()), queue.tid());
        let lying = self
            .given
            .lines()
            .iter()
            .filter_map(Line::lies)
            .filter(|lying| lying.lane == lane)
            .reduce(Lying::first)?;
        Some(Given {
            going: Going::new(on, lying.id, lying.manner),
            came: Came::Nothing,
        })
    }

    /// The blocks that the port owes the controller: one for each frame that ended.
    fn owed_blocks(&self) -> usize {
        let given = self.given.lines().iter().take(I::CONTROLLERS);
        given.filter(|line| line.ended().is_some()).count()
    }

    fn kept_back(&self) -> usize {
        // Of each line that the engine writes itself one, while nothing of it is out.
        let given = self.given.lines().iter().skip(I::CONTROLLERS);
        let own = core::iter::once(&self.written).chain(given);
        let free = own.filter(|line| line.is_empty()).count();
        free.saturating_add(self.owed_blocks())
    }

    /// Whether a beacon waits for the air or is on it at `now`, and its time is not over: until its end
    /// the interface starts nothing else (IEEE Std 802.11-2024, 11.1.3.2, NOTE 1).
    pub(super) fn beacon_goes(&self, now: Instant) -> bool {
        let beacon = self.given.lines().get(BEACON_LINE.get());
        beacon.is_some_and(|line| line.goes(now))
    }

    /// Whether the frame at the head of the interface's own `list` missed, and no data
    /// of its category went since.
    fn missed(&self, list: OwnList) -> bool {
        self.lines().any(|line| line.missed(list, self.lines()))
    }

    /// Say in the reply that lies in `list` whether more waits for its client, which
    /// polled for it, or that nothing is said to one that listens (IEEE Std 802.11-2024,
    /// 9.2.4.1.8).
    fn say_more<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &self,
        port: &mut P,
        list: OwnList,
        more: &impl Fn(&P, Peer<PEERS>) -> BufferedTraffic,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let Some((id, link)) = self
            .written
            .lies()
            .filter(|lying| lying.lane == Lane::Own(list))
            .map(|lying| (lying.id, lying.link))
        else {
            return;
        };
        let Some((peer, _)) = self
            .plane
            .of_serial(link)
            .filter(|(peer, _)| self.laid_answer(*peer).is_some())
        else {
            return;
        };
        let says = if self.goes(peer) != Goes::Reply {
            BufferedTraffic::Clear
        } else if self.owes_reply(peer) {
            BufferedTraffic::Buffered
        } else {
            more(port, peer.peer())
        };
        port.rewrite(TxList::Own(I::ROLE, list), |record, mpdu| {
            if matches!(record.what, What::Own(whose, _) if whose == id)
                && let Some(field) = mpdu.first_chunk_mut::<2>()
            {
                set_more_data(field, says);
            }
        });
    }

    /// Whether a frame of the interface's own lies in the port: one of a line, or one in a list that lost
    /// its line ([`Line::given_up`]) and leaves as it comes to the head.
    fn own_frames<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &self,
        port: &P,
    ) -> OwnFrames
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        if self.lines().any(|line| line.lies().is_some()) || !port.held().own(I::ROLE).is_empty() {
            OwnFrames::Lie
        } else {
            OwnFrames::None
        }
    }

    /// Publish what the interface wrote itself, one frame at most, when its hardware queue is free
    /// and `turn` is the frame's; none of the category `but`. `more` says whether data waits for a
    /// peer.
    ///
    /// An interface without a frame of its own answers at once: [`Self::write_own`] looked at its lines
    /// in this section, at the same time.
    fn publish_own<D, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Turns<'_, D>,
        turn: (OwnTurn, Option<WmmAccessCategory>),
        more: &impl Fn(&P, Peer<PEERS>) -> BufferedTraffic,
    ) -> Publishing
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
        D: BackoffSource,
    {
        if self.own_frames(port) == OwnFrames::None {
            #[cfg(test)]
            self.finds_nothing(|part| part.publish_lying(port, gate, starting, turn, more));
            return Publishing::Nothing;
        }
        self.publish_lying(port, gate, starting, turn, more)
    }

    /// The walk that was left out finds nothing, and leaves the lines, the questions and the station's word as
    /// they are.
    #[cfg(test)]
    fn finds_nothing(&mut self, walk: impl FnOnce(&mut Self) -> Publishing) {
        let stands = |part: &Self| {
            let lines: std::vec::Vec<_> = part.lines().map(Line::key).collect();
            let queries: std::vec::Vec<_> =
                part.plane.links().map(|peer| part.query(peer)).collect();
            (lines, queries, std::format!("{:?}", part.says))
        };
        let before = stands(self);
        assert_eq!(walk(self), Publishing::Nothing);
        assert_eq!(stands(self), before);
    }

    /// [`Self::publish_own`], of an interface that may have a frame there.
    fn publish_lying<D, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Turns<'_, D>,
        (turn, but): (OwnTurn, Option<WmmAccessCategory>),
        more: &impl Fn(&P, Peer<PEERS>) -> BufferedTraffic,
    ) -> Publishing
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
        D: BackoffSource,
    {
        self.look(port, starting.now);
        let rests = self.beacon_goes(starting.now);
        let on = port.channel();
        let lying = |list: OwnList| {
            self.lines()
                .filter_map(Line::lies)
                .filter(move |lying| lying.lane == Lane::Own(list))
        };
        // What waits for its place keeps its list, and what is for the same place behind it.
        let stays = |list: OwnList| {
            lying(list).any(|lying| {
                self.stays(lying.manner.goes, on)
                    || (matches!(list, OwnList::Elsewhere(_)) && lying.follows(self.lines()))
            })
        };
        let waits = |list: &OwnList| {
            let contender = list.contender();
            let turn_is = match (contender, turn) {
                (TxContender::Beacon, OwnTurn::Beacon) => true,
                (TxContender::Beacon, _) | (_, OwnTurn::Beacon) => false,
                (_, OwnTurn::Missed) => !rests,
                (_, OwnTurn::First) => !rests && !self.missed(*list),
            };
            turn_is
                && !stays(*list)
                && but.is_none_or(|but| contender != TxContender::Category(but))
                && port.air(contender) == HardwareIs::Free
                && port.queue(TxList::Own(I::ROLE, *list)).waiting().get() != 0
        };
        // Of those of one contender the one that was laid first.
        let first = |one: OwnList, other: OwnList| {
            if one.contender() != other.contender() {
                return one;
            }
            match (lying(one).reduce(Lying::first), lying(other).next()) {
                (Some(laid), Some(lies)) if lies.before(laid) => other,
                _ => one,
            }
        };
        let Some(list) = OwnList::every().filter(waits).reduce(first) else {
            return Publishing::Nothing;
        };
        if I::ROLE == VifRole::AccessPoint {
            self.say_more(port, list, more);
        }
        let installed = |peer: PeerOf<I, COUNT>| self.keys.place(peer.index()).installed();
        let ends = self.plane.ends_on(on);
        let came = port.on_channel(|port, on| {
            // Asked of the one frame that the port has at the head.
            let going = |record: &Frame| {
                let What::Own(id, _) = record.what else {
                    return None;
                };
                let mut lies = self.lines().filter_map(Line::lies);
                let lying = lies.find(|lying| lying.id == id)?;
                Some(Going::new(on, lying.id, lying.manner))
            };
            self.plane
                .attempt_own(port, gate, (list, ends), (going, installed), starting)
        });
        self.own_came(came);
        match came {
            Came::Went(_) => Publishing::Went,
            Came::Left(..) => Publishing::Dropped,
            Came::Stays(..) | Came::Nothing => Publishing::Nothing,
        }
    }

    /// How the frame of `record`, of one of the lines, goes, while it is not given up.
    fn own_manner(&self, record: &Frame) -> Option<Manner> {
        let What::Own(id, _) = record.what else {
            return None;
        };
        self.lines()
            .find_map(|line| line.of(id))
            .map(|lying| lying.manner)
    }

    /// A chain of an own list of the interface ended, as was read at `now`.
    fn own_ended(&mut self, ended: OwnEnded, now: Instant) {
        // A BlockAck is what answers a BlockAckReq.
        if let Came::Left(id, Fate::Answered) = ended.came
            && let OwnKind::Request(tid) = id.kind
            && let Some(link) = self.written.of(id).map(|lying| lying.link)
            && let Some((_, linked)) = self.plane.of_serial_mut(link)
        {
            linked.block_ack_came(tid, now);
        }
        if let TxContender::Category(category) = ended.contender {
            self.plane.contended(category, ended.window);
        }
        self.own_came(ended.came);
    }

    /// What became of a frame of a line.
    fn own_came(&mut self, came: Came) {
        // A client that sleeps was sent its answer.
        if let Came::Went(OwnId {
            kind:
                OwnKind::Response(_)
                | OwnKind::Delba(_)
                | OwnKind::Ends(_)
                | OwnKind::Query
                | OwnKind::Empty,
            ..
        }) = came
            && let Some(link) = self.written.lies().map(|lying| lying.link)
            && let Some((_, linked)) = self.plane.of_serial_mut(link)
        {
            linked.kept.poll_is(Retrieval::Reply);
        }
        let answered = match came {
            Came::Left(id, Fate::Answered) => self.lines().find_map(|line| line.of(id)),
            Came::Left(..) | Came::Went(_) | Came::Stays(..) | Came::Nothing => None,
        };
        if let Some(link) = answered.map(|lying| lying.link)
            && let Some((_, linked)) = self.plane.of_serial_mut(link)
        {
            linked.answers();
        }
        // A name is of one line: the others do not know it.
        for given in self.given.lines_mut() {
            given.came(came);
        }
        self.written.came(came);
        self.wrote();
    }

    /// Read what the frame that the interface wrote itself came to, when it ended. What left with
    /// attempts to make is owed again while its link holds; a request for an agreement while the
    /// link rests alone, for its controller waits for an end.
    fn wrote(&mut self) {
        let Some((id, link, fate)) = self.written.ended() else {
            return;
        };
        self.written.read();
        if let OwnKind::Null(_) = id.kind {
            self.says = Says::Ended(fate);
            return;
        }
        let Some((peer, linked)) = self.plane.of_serial_mut(link) else {
            return;
        };
        match id.kind {
            OwnKind::Response(tid) | OwnKind::Delba(tid) => {
                linked.kept.replied(fate);
                let lane = RxLane {
                    peer: peer.index(),
                    tid,
                };
                match fate {
                    Fate::Answered | Fate::Unanswered => self.agreements.sent(lane),
                    Fate::Unsent | Fate::CutShort => self.agreements.unsent(lane),
                }
            }
            OwnKind::Query | OwnKind::Ends(_) => {
                linked.kept.replied(fate);
                // Its client fell asleep or its link rests, and it is owed again; its time ends it.
                linked.kept.query = match (fate, linked.kept.query) {
                    (Fate::Unsent | Fate::CutShort, Query::Written(question, how)) => {
                        Query::Waits(question, how)
                    }
                    (fate, _) => Query::Ended(fate),
                };
            }
            OwnKind::Request(tid) => linked.request_ended(tid, fate),
            OwnKind::Empty => linked.kept.replied(fate),
            OwnKind::Ask(tid) => {
                let key = self.keys.place(peer.index()).is();
                let sleep = linked.kept.passes(self.radio.air, key);
                linked.kept.ask_ended(&mut linked.numbers, tid, fate, sleep);
            }
            OwnKind::Null(_) | OwnKind::Given => {}
        }
    }

    /// `peer`'s key is `next` once its air is quiet ([`PeerKey::next`]): the write waits.
    pub(super) fn next_key(
        &mut self,
        peer: PeerOf<I, COUNT>,
        next: Option<KeyRoom>,
    ) -> Option<EmptyKeyRoom> {
        self.writes.insert(peer.index());
        self.keys.change(peer.index()).next(next)
    }

    /// `peer`'s key that waits is written, once its air is quiet: a removal and the next key's
    /// installation at most, told as one. What was written last.
    fn write_key<
        E: EventSink<DataEvent>,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        peer: PeerOf<I, COUNT>,
        port: &mut P,
        events: &mut E,
    ) -> Option<Keyed>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        if self.keys.place(peer.index()).is() != KeyIs::Writing {
            self.writes.remove(peer.index());
            return None;
        }
        if !quiet(port, peer.peer())
            // Whoever it is for: it is one frame.
            || own_now(port, I::ROLE, |now| now.out.get() != 0)
        {
            return None;
        }
        let mut last: Option<Keyed> = None;
        // A removal and the next key's installation at most.
        for _ in 0..2 {
            let Some(keyed) = self.keys.change(peer.index()).write(port) else {
                break;
            };
            // What the port holds unpublished was written under the old
            // key: it takes the numbers of the one that replaces it, or is
            // withdrawn, its numbers back. Nothing is published between a
            // removal and the installation after it.
            let next = self.keys.place(peer.index()).is();
            match (last.map(|last| last.written), keyed.written, next) {
                (None, KeyWritten::Removed, KeyIs::Writing) => {}
                (Some(KeyWritten::Removed), KeyWritten::Installed, _) => {
                    self.rekeyed(peer, port, events);
                }
                _ => self.keyed(peer, port, events),
            }
            last = Some(keyed);
        }
        last
    }

    /// The transmit key of `peer`'s link changed: what the port holds,
    /// written under the old one, is withdrawn, no chain of it on the air
    /// since the write waited.
    fn keyed<E: EventSink<DataEvent>, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        peer: PeerOf<I, COUNT>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        // What is being written goes under no key any more.
        disown(peer.peer(), port);
        for tid in WmmUserPriority::ALL {
            self.left_behind(peer.queue(tid), port, events);
        }
    }

    /// Withdraw what waits in `queue`, which goes under no key any more.
    fn left_behind<
        E: EventSink<DataEvent>,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        queue: QueueOf<I, COUNT>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let went = withdraw_queue(queue.id(), port, events);
        self.withdrawn(queue);
        // Of an ended link nothing is numbered any more.
        let Some((linked, own)) = self.plane.numbered(queue.peer()) else {
            return;
        };
        // A number never transmitted named nothing to anyone: the
        // TID's counter goes back to the oldest of them, when they are
        // its last draws. A named TID's list holds nothing of it, so
        // nothing sets it back below its told number.
        linked.rewind(queue.tid(), own, |next| went.rewind_to(next));
        // A number that was transmitted was seen: the window moves past
        // it and a BlockAckReq to its new head is owed.
        if went.transmitted {
            linked.rehead(queue.tid());
        }
    }

    /// `peer`'s pairwise key was replaced, no chain of it on the air: what the
    /// port holds of it, written under the old one, takes the new one's numbers
    /// ([`Linked::renumber`]), whatever chain of another peer is on the air.
    /// What finds no number is withdrawn.
    fn rekeyed<
        E: EventSink<DataEvent>,
        const PEERS: usize,
        const BYTES: usize,
        const FRAMES: usize,
    >(
        &mut self,
        peer: PeerOf<I, COUNT>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        // Without a link nothing of the peer waits.
        let Some(serial) = self.plane.linked(peer).map(Linked::serial) else {
            return;
        };
        for tid in WmmUserPriority::ALL {
            let queue = peer.queue(tid);
            let air = self.keys.change(peer.index()).air();
            let renumbered = match (air, self.plane.linked_mut(peer)) {
                (KeyAir::Quiet(Some(numbers)), Some(linked)) => {
                    linked.renumber(queue.id(), port, numbers)
                }
                (KeyAir::Quiet(_) | KeyAir::Waits, _) => Err(NotRenumbered),
            };
            if let Err(NotRenumbered) = renumbered {
                self.left_behind(queue, port, events);
            }
        }
        // What lies of the peer's in the interface's own lists goes on as its data does.
        let key = self.keys.change(peer.index());
        for list in TxList::own(I::ROLE) {
            port.rewrite(list, |record, mpdu| {
                if record.link == serial
                    && record.number != PacketNumberOf::Nobody
                    && let KeyAir::Quiet(Some(numbers)) = key.air()
                    // Without a number it stays under the old key, and does not go.
                    && let Ok(drawn) = numbers.draw(CcmpKeyId::PAIRWISE)
                {
                    own::renumber(record, mpdu, drawn);
                }
            });
        }
    }

    /// The TID of `peer`'s link that is named with its number.
    #[cfg(test)]
    pub(super) fn number_of(
        &self,
        peer: PeerOf<I, COUNT>,
    ) -> Option<(
        WmmUserPriority,
        oer_protocols_ieee80211_wire::sequence::SequenceNumber,
    )> {
        match self.plane.linked(peer)?.numbers.hold() {
            Hold::Named(tid, number) => Some((tid, number)),
            Hold::Nothing | Hold::Draining(_) => None,
        }
    }

    /// The number of each draining TID whose list in the port is empty is named
    /// ([`super::NamePlace::Named`]).
    fn drained<const PEERS: usize, const BYTES: usize, const FRAMES: usize>(&mut self, port: &P)
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        #[cfg(test)]
        for peer in self.left_out() {
            let hold = self.plane.linked(peer).map(|linked| linked.numbers.hold());
            assert!(
                !matches!(hold, Some(Hold::Draining(_))),
                "{peer:?} was not looked at"
            );
        }
        for peer in self.looks().each().map(PeerOf::of_index) {
            let hold = self.plane.linked(peer).map(|linked| linked.numbers.hold());
            let Some(Hold::Draining(tid)) = hold else {
                continue;
            };
            // None of its numbers waits in the port or is on the air.
            // What is being written for it takes the next ones.
            let now = port.queue(peer.queue(tid).id().list());
            if now.laid.get() != 0 || now.lent.get() != 0 {
                continue;
            }
            let linked = self.plane.linked_mut(peer);
            if let Some(tids) = linked.and_then(|linked| linked.numbers.tids_mut()) {
                tids.hold = Hold::Named(tid, tids.next(tid));
            }
        }
    }
}

impl<Pace: RateControl> Kept<Pace> {
    /// What an end of the peer's data teaches its controller.
    fn learns<A: AckSnr, B: BlockAckSnr, D>(&mut self, lesson: RateLesson<A, B, D>, now: Instant) {
        match lesson {
            RateLesson::Single { attempts, left } => self.rates.alone_left(now, attempts, &left),
            RateLesson::Aggregate { tally, outcome } => {
                self.rates.aggregate_settled(now, tally, &outcome);
            }
        }
    }
}

/// Whether the port holds nothing of `queue`, laid or being written.
pub(super) fn empty<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    queue: QueueId<PEERS>,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let now = port.queue(queue.list());
    now.laid.get() == 0 && now.lent.get() == 0
}

/// Whether of a list of the own ones of the interface of `role` that holds something `is` does.
fn own_now<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    role: VifRole,
    is: impl Fn(QueueNow<FRAMES>) -> bool,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let held = port.held().own(role);
    let mut lists = OwnList::every().filter(|list| held.has(*list));
    lists.any(|list| is(port.queue(TxList::Own(role, list))))
}

/// What is lent for `peer` is nobody's: each buffer is free as it comes back.
pub(super) fn disown<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    peer: Peer<PEERS>,
    port: &mut P,
) where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    for tid in WmmUserPriority::ALL {
        port.disown(QueueId::new(peer, tid));
    }
}

/// What an interface has on the air, of a peer's and of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OnAir {
    Nothing,
    Chains,
}

/// What the interface of `role` has on the air for `peer`, and in its own lists.
pub(super) fn on_air<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    role: VifRole,
    peer: Peer<PEERS>,
) -> OnAir
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    if quiet(port, peer) && !own_now(port, role, |now| now.out.get() != 0) {
        OnAir::Nothing
    } else {
        OnAir::Chains
    }
}

/// Whether no chain laid for `peer` is on the air: each that was went under
/// the key installed then. Another peer's goes under its own key.
fn quiet<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    peer: Peer<PEERS>,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let held = port.held();
    WmmUserPriority::ALL
        .into_iter()
        .map(|tid| QueueId::new(peer, tid))
        .filter(|queue| held.data.has(*queue))
        .all(|queue| port.queue(queue.list()).out.get() == 0)
}
