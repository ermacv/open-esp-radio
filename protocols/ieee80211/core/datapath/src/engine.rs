//! The engine's transmit half (`design/engine-contract-2026-11-15.md`,
//! B3e, under `design/port-contract-2026-11-16.md` where the two differ):
//! one sans-IO core an interface, between the port, the network's
//! transport and the interface's controller.
//!
//! **A state is a sum.** The engine is written where it lives, once, of
//! its interface's rights ([`Engine::place`]), and holds every place of the
//! contract for the installation's life: the data plane, the
//! gate's, the keys', the groups', the receive agreements' and the rule's
//! places. The data's state is stopped or flowing; a peer's entry is free, or linked with its link. Where a large value is built into a
//! variant (a link at an association), the copy is marked at its site for
//! the audit of copies and frames.
//!
//! The data's stop answers at once: the intake closes, every link ends,
//! and what the port holds of an ended link on a free hardware queue is
//! withdrawn. A chain still on the air stays the port's: the radio's stop
//! ends it, and at the radio's stop the places rest in place
//! ([`StoppedData::rest`]), each chain the stop ended settled, its frames
//! lost with their fate unknown, and every frame left withdrawn.
//!
//! A controller lent the engine in its step reads a **view of a place** and
//! acts on its variant: a transition is a method of the variant's handle,
//! so it exists only where it may happen, and nothing outlives the step:
//!
//! - [`DataPlace`]: [`RestedData::flows`]; [`FlowingData::peer`],
//!   [`FlowingData::gate`], [`FlowingData::stop`]; [`StoppedData::rest`];
//! - [`PeerPlace`]: `FreePeer::link`; [`LinkedPeer::unlink`],
//!   [`LinkedPeer::hold`], [`LinkedPeer::release`],
//!   [`LinkedPeer::own_number`], [`LinkedPeer::naming`],
//!   [`LinkedPeer::bar_owed`], [`LinkedPeer::tx_agreement_ended`];
//! - [`NamePlace`]: [`UnnamedTids::name`]; [`DrainingTid::release`];
//!   [`NamedTid::release`],
//!   [`NamedTid::tx_agreement`]: a TID's agreement begins only on its named
//!   number;
//! - the gate's, the contract's own ([`GateNow`]), lent with the port
//!   inside [`FlowingData::gate`], which makes the intake's pass after it;
//!   its closing ends in the port ([`Told::gate_closed`]);
//! - [`KeyPlace`]: [`EmptyKey::install`], [`InstalledKey::renew`],
//!   [`InstalledKey::remove`]: a key goes into an empty place alone;
//! - [`GroupKeyPlace`], a group key's by its key ID:
//!   [`EmptyGroupKey::install`], [`InstalledGroupKey::remove`]. A key, a receive agreement and
//!   the receive rule are written through the port at once, in the
//!   engine's step; a peer's key only while no chain of that peer
//!   is on the air, which the engine waits for itself: the peer's data
//!   stands until the write ([`Told::key_ended`]).
//!
//! The pump calls the sections, functions of what woke it, each lent the
//! port, the network's end, the rate policy, the events' sink and the
//! controller's end ([`Turn`]): [`Engine::offered`] (the intake: answers, raises,
//! grants, publish, again while it moved something, within one budget; a
//! budget that ran out with more to grant owes a round), [`Engine::round`]
//! and [`Engine::transmitted`] (each chain's end, pulled, its settlement,
//! the gate's closing and the key that waits, the intake). The pump makes the installation machine's
//! `Rest` of the answer.
//!
//! Data is sent by one code whoever it is for ([`DataPlane`]): a station's
//! to its access point, an access point's to its clients, aggregated under
//! each peer's transmit agreements. Each MSDU is written by the network in a buffer the
//! engine lends it ([`crate::network`]) and laid in the port's
//! book ([`EnginePort`]), and each
//! publication is named from the records the port shows. The roles differ in
//! whom an MSDU goes to and whose frames are heard ([`InterfaceRole::ROLE`]),
//! and in nothing else: each peer has its link, its key and its agreements.
//!
//! An engine has one interface, whose rights it takes for the installation's
//! life ([`Engine::place`]).

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::{NonZeroU8, NonZeroUsize};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, BackoffSource, ControlCommands, EmptyGroup, FrontLength,
    GateIs, GateNow, GroupNow, GroupPlace, GroupSlot, Ieee80211Capabilities, InterfaceLayout,
    InterfaceRights, InterfaceRole, KeyWritten, NotLaid, PLACES, PairwiseSlot, PortRate, PortSink,
    RadioLayout, ReceiveOff, Received, RetryPlan, RulePlace, RxMetadata, Signal,
    Station as StationRole, Stopped, TbttEvent, TransmitGate, TxFacts, TxTypes, UnitHandle,
    VifRole,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_installation::Rest;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    BankShare, RX_BLOCK_ACK_WINDOW, RxBlockAckReply, RxBlockAckStorage, RxBlockAckTypes, RxLane,
};
#[cfg(test)]
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpReplayLane;
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState;
use oer_protocols_ieee80211_core_upper_mac::duplicate::RxDuplicateFilter;
pub use oer_protocols_ieee80211_core_upper_mac::fragmentation::FragmentContext;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::Fragments;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckAction;
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::management::AssociationId;
#[cfg(test)]
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;
use oer_protocols_ieee80211_wire::station_power_save::StaPowerManagement;

use crate::events::{DataEvent, DataLoss};
use crate::network::Said;
use crate::numbers::LinkSpace;
pub use crate::plane::NewLink;
use crate::plane::{
    AggregateRates, BssData, DataPlane, NotRenumbered, PlanRates, PpduPlan, Publishing, RateLesson,
    Starting, TxWindow, rest_port, withdraw_queue,
};
use crate::queues::{PeerSet, QueueId, QueueSet, TxQueues, rank};
use crate::record::free;
pub use crate::record::{AggregatePlan, EnginePort, EngineTx, Frame, SinglePlan};

pub use crate::network::{Answer, Grant, More, Network, Priorities, Receives, Sends};

/// The rate policy the engine asks a publication's rates of and teaches
/// each end. A generic parameter of its sections, so its set is closed.
pub trait Rates<'id, K> {
    /// The plan of a single MPDU of a publication's `plan`, asked at each
    /// publication (its stage) and settlement (its transmissions).
    ///
    /// There is always one. A linked peer has a rate that both sides have and the channel
    /// carries: an association without one is refused as it is made. So a policy whose own
    /// rates the channel carries none of ends with the slowest that it does. A queue that
    /// could not go would hold its category: it has the least air, and its frame that waits
    /// bars the others.
    fn single<const PEERS: usize>(&mut self, plan: PpduPlan<PEERS>) -> RetryPlan<PortRate<'id, K>>;

    /// The rates of an aggregate of a publication's `plan`; `None` when the
    /// policy sends no aggregate now, and the list's head goes as a single
    /// MPDU. The answer may stay unused, and being asked changes nothing in
    /// the policy ([`PlanRates::aggregate`]).
    fn aggregate<const PEERS: usize>(
        &mut self,
        plan: PpduPlan<PEERS>,
    ) -> Option<AggregateRates<'id, K>>;

    /// What an end of `peer`'s data teaches.
    fn learn<A: Copy, B: Copy, D: Copy, const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        lesson: RateLesson<A, B, D>,
        now: Instant,
    );
}

/// The policy's rates, as the plane asks them.
struct Planned<'a, R>(&'a mut R);

impl<'id, K, R: Rates<'id, K>, const PEERS: usize> PlanRates<'id, K, PEERS> for Planned<'_, R> {
    fn single(&mut self, plan: PpduPlan<PEERS>) -> RetryPlan<PortRate<'id, K>> {
        self.0.single(plan)
    }

    fn aggregate(&mut self, plan: PpduPlan<PEERS>) -> Option<AggregateRates<'id, K>> {
        self.0.aggregate(plan)
    }
}

/// The sink of a port's service: the TBTT goes to the controller.
struct Tbtt<'a, 'id, C> {
    told: &'a mut C,
    brand: PhantomData<fn(&'id ()) -> &'id ()>,
}

impl<'a, 'id, C> Tbtt<'a, 'id, C> {
    const fn of(told: &'a mut C) -> Self {
        Self {
            told,
            brand: PhantomData,
        }
    }
}

impl<'id, C: Told<'id>> PortSink for Tbtt<'_, 'id, C> {
    fn tbtt(&mut self, event: TbttEvent) {
        self.told.tbtt(event);
    }
}

/// What the engine tells the interface's controller in a section, handed
/// over at once: the pump's end of the controller.
pub trait Told<'id> {
    /// The port served a TBTT of the station's schedule.
    fn tbtt(&mut self, event: TbttEvent);

    /// The gate's closing ended: the gate is shut.
    fn gate_closed(&mut self);

    /// A key's write that waited for the air is written.
    fn key_ended<const PEERS: usize>(&mut self, peer: Peer<PEERS>, end: KeyWritten);

    /// The receive agreements owe `peer` a reply (an ADDBA Response or a
    /// DELBA): its linked peer's `rx_reply` holds it.
    fn reply_owed<const PEERS: usize>(&mut self, peer: Peer<PEERS>);

    /// A received management frame or EAPOL of `peer` (`None`: of no linked
    /// peer), read in place inside the round: it goes back to the ring
    /// after the call. A Block Ack Action among them is verified by the
    /// controller, which hands a receive agreement's back
    /// (`LinkedPeer::verified_action`).
    fn frame<M: RxMetadata, const PEERS: usize>(
        &mut self,
        peer: Option<Peer<PEERS>>,
        frame: &Received<'_, M>,
    );

    /// What an access point hears of its clients, before the frame that says
    /// it goes its own way. A station's engine tells none.
    fn client<const PEERS: usize>(&mut self, event: ClientEvent<PEERS>);

    /// The TID `peer`'s link named ([`UnnamedTids::name`]) has nothing in
    /// the port's places: `number` is the one its next data MPDU carries,
    /// for an ADDBA Request's Starting Sequence Number (IEEE Std
    /// 802.11-2020, 9.4.1.13).
    fn tid_named<const PEERS: usize>(
        &mut self,
        peer: Peer<PEERS>,
        tid: WmmUserPriority,
        number: SequenceNumber,
    );
}

/// What an access point's controller is told of a client from the frames the
/// ring gave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientEvent<const PEERS: usize> {
    /// The client said whether it listens: with its first frame, and as it
    /// changes.
    Power(Peer<PEERS>, StaPowerManagement),
    /// The client asked for one frame, by the identifier it says is its own.
    Polled(Peer<PEERS>, AssociationId),
    /// Data or a PS-Poll came from an address that has no link.
    Stranger(IndividualAddress),
}

/// What one section is lent: the port, the network's end, the rate policy,
/// the events' sink, the controller's end, the source of the backoff draws
/// and the section's one instant.
pub struct Turn<'t, P, N, R, E, C, D> {
    pub port: &'t mut P,
    pub network: &'t mut N,
    pub rates: &'t mut R,
    pub events: &'t mut E,
    pub told: &'t mut C,
    /// The source each chain's start draws its backoff of
    /// ([`BackoffSource`]).
    pub draws: &'t mut D,
    pub now: Instant,
}

/// A peer of an engine of `PEERS`: an index of its table, checked when it
/// is made, the one check of a peer's number.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Peer<const PEERS: usize>(Index<PEERS>);

impl<const PEERS: usize> Peer<PEERS> {
    /// The peer at `index`, when the table has it.
    pub const fn new(index: u8) -> Option<Self> {
        match Index::try_from_byte(index) {
            Some(index) => Some(Self(index)),
            None => None,
        }
    }

    /// Its number, as the controller names it.
    pub const fn to_u8(self) -> u8 {
        self.0.to_u8()
    }

    /// The peer at a table's `index`.
    pub(crate) const fn of_index(index: Index<PEERS>) -> Self {
        Self(index)
    }

    /// Every peer, in their order.
    pub(crate) fn every() -> impl Iterator<Item = Self> {
        Index::every().into_iter().map(Self)
    }

    /// Its entry of a table of the peers.
    pub(crate) fn read<T: Copy>(self, table: &[T; PEERS]) -> T {
        self.0.read(table)
    }

    pub(crate) fn entry<T>(self, table: &[T; PEERS]) -> &T {
        self.0.entry(table)
    }

    pub(crate) fn slot<T>(self, table: &mut [T; PEERS]) -> &mut T {
        self.0.slot(table)
    }
}

/// A station's one peer: its access point.
pub const ACCESS_POINT: Peer<1> = Peer(Index::FIRST);

/// The link's numbers have no space of that kind: a link without QoS has
/// no TID spaces (its peer did not negotiate QoS).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoSpace;

/// The layout of an installation of one interface of role `I`, a pairwise key
/// place a peer: what an engine runs on.
pub type EngineLayout<I, const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
    RadioLayout<(InterfaceLayout<I, PEERS, GROUPS, AGREEMENTS>,)>;

/// The layout of a station alone.
pub type StationLayout<const GROUPS: usize, const AGREEMENTS: usize> =
    EngineLayout<StationRole, 1, GROUPS, AGREEMENTS>;

/// The layout of an access point of `PEERS` clients alone.
pub type AccessPointLayout<const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
    EngineLayout<AccessPointRole, PEERS, GROUPS, AGREEMENTS>;

/// A station's link to its access point, as its controller makes it, with
/// what the BSS it joined goes by.
pub struct StationLink<K, L> {
    pub bss: BssData<K>,
    pub link: NewLink<L>,
}

/// What the controller was last told of a client's power state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PowerTold {
    /// Nothing: no frame of the client's came on this link.
    Nothing,
    Said(StaPowerManagement),
}

/// What the engine keeps of an installed group key, in the key's place.
pub struct GroupKey {
    /// The key ID its frames name.
    key_id: GroupKeyId,
    /// The highest packet number taken as received, a lane a TID.
    receive: CcmpRxReplayState,
}

/// The owners the receive agreements hold: the port's slots and running
/// agreements, and the handles of the units the reorder retains.
pub struct EngineAgreements<'id, I, K>(PhantomData<(Brand<'id>, Of<I>, K)>);

/// The interface a type is of.
type Of<I> = fn() -> I;

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = fn(&'id ()) -> &'id ();

impl<'id, I: InterfaceRole, K: Ieee80211Capabilities> RxBlockAckTypes
    for EngineAgreements<'id, I, K>
{
    type Frame = UnitHandle<'id>;
    type Caps = K;
}

/// The receive agreements of the data: `AGREEMENTS` banks, each the port's
/// slot's place, for the agreements of `PEERS` peers, and a cell for each
/// place a port may have, since every unit the reorder retains is in one.
type Agreements<'id, I, K, const PEERS: usize, const AGREEMENTS: usize, const WINDOW: usize> =
    RxBlockAckStorage<'id, I, EngineAgreements<'id, I, K>, PEERS, AGREEMENTS, PLACES, WINDOW>;

/// The radio's and the interface's places and parts, built once for the
/// installation's life: they stay while the data flows and while it is
/// stopped, and rest at each radio's stop.
struct Places<
    'id,
    I: InterfaceRole,
    P: TxTypes + oer_protocols_ieee80211_contracts_lower_mac::PortBase<'id>,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> {
    /// The data plane: the BSS and each peer, with all that its link is.
    plane: DataPlane<P::Caps, P::Link<I>, Kept, PEERS>,
    /// The installation's transmit gate, whose state lies here alone.
    gate: TransmitGate<'id>,
    /// The peers' pairwise key places, each with the write that waits for its
    /// peer's air.
    keys: [PeerKey<'id, I>; PEERS],
    /// The group key places: a station's hold the keys it receives group
    /// frames with, at most one of a key ID; an access point's stay empty
    /// until step 16 installs its keys through the engine.
    groups: [GroupPlace<'id, I, GroupKey>; GROUPS],
    /// The peers' receive agreements and the reorder.
    agreements: Agreements<'id, I, P::Caps, PEERS, AGREEMENTS, WINDOW>,
    /// The received units the engine holds for the network.
    receive: Receive<'id>,
    /// The interface's receive rule's place, off: the engine holds it idle,
    /// its controller asks for its rule (step 16 sets it through the
    /// engine).
    rule: RulePlace<'id, I>,
}

impl<
    'id,
    I: InterfaceRole,
    P: TxTypes + oer_protocols_ieee80211_contracts_lower_mac::PortBase<'id>,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Places<'id, I, P, PEERS, GROUPS, AGREEMENTS, WINDOW>
{
    /// The places of `plane`, the pairwise keys' slots, the
    /// group slots, the receive agreements, the receive rule, the gate and
    /// the receive half.
    fn new(
        plane: DataPlane<P::Caps, P::Link<I>, Kept, PEERS>,
        keys: [PairwiseSlot<'id, I>; PEERS],
        groups: [GroupSlot<'id, I>; GROUPS],
        agreements: Agreements<'id, I, P::Caps, PEERS, AGREEMENTS, WINDOW>,
        rule: ReceiveOff<'id, I>,
        gate: TransmitGate<'id>,
        receive: Receive<'id>,
    ) -> Self {
        Self {
            plane,
            gate,
            keys: keys.map(PeerKey::new),
            groups: groups.map(GroupPlace::new),
            agreements,
            receive,
            rule: RulePlace::new(rule),
        }
    }
}

/// The data's state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Data {
    /// The data is stopped: nothing is laid or published, and what the run
    /// wrote stays until the radio's stop.
    Stopped,
    /// The places rest, as before the first run.
    Rested,
    /// The data flows, of an interface with `R`.
    Flowing(IndividualAddress),
}

/// Whether a link's data goes, as its controller says: at the link's making,
/// and at each hold and release of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Carrying {
    /// Its data goes.
    Carrying,
    /// Its data waits, and what the peer sends of it is refused.
    Held,
}

/// A link's [`Carrying`], and since when it is held: of the links with a frame
/// laid the one held longest gives a buffer that another's data needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Carriage {
    Carrying,
    Held { since: Instant },
}

impl Carriage {
    const fn new(carrying: Carrying, now: Instant) -> Self {
        match carrying {
            Carrying::Carrying => Self::Carrying,
            Carrying::Held => Self::Held { since: now },
        }
    }

    const fn is(self) -> Carrying {
        match self {
            Self::Carrying => Carrying::Carrying,
            Self::Held { .. } => Carrying::Held,
        }
    }

    /// Hold it from `now` on, or as long as it is held already.
    const fn hold(&mut self, now: Instant) {
        if let Self::Carrying = self {
            *self = Self::Held { since: now };
        }
    }
}

/// Whether a TID's intake is held for a number the controller names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Hold {
    Nothing,
    /// The TID was named: its number is told once the port's places hold
    /// nothing of it, so nothing of it is below the number.
    Draining(WmmUserPriority),
    /// Its number was told: it waits for the agreement's start on it, or
    /// for the controller's release.
    Named(WmmUserPriority, SequenceNumber),
}

impl Hold {
    /// The TID whose intake waits.
    const fn tid(self) -> Option<WmmUserPriority> {
        match self {
            Self::Nothing => None,
            Self::Draining(tid) | Self::Named(tid, _) => Some(tid),
        }
    }
}

/// What the engine keeps of a linked peer beside its link.
struct Kept {
    carriage: Carriage,
    hold: Hold,
    /// The last frame accepted from the peer in each of its sequence
    /// spaces: a link's, so a new link remembers nothing of the last.
    accepted: RxDuplicateFilter,
    /// When a frame of it last came, or its link was made.
    heard: Instant,
    /// What its frames said of its power state.
    told: PowerTold,
}

/// The sooner of two rests: a round before any wake, else the earlier
/// instant, a wake with none being the latest.
fn earliest(first: Rest, second: Rest) -> Rest {
    match (first, second) {
        (Rest::Round, _) | (_, Rest::Round) => Rest::Round,
        (Rest::Wake(Some(a)), Rest::Wake(Some(b))) => Rest::Wake(Some(a.min(b))),
        (Rest::Wake(Some(at)), Rest::Wake(None)) | (Rest::Wake(None), Rest::Wake(Some(at))) => {
            Rest::Wake(Some(at))
        }
        (Rest::Wake(None), Rest::Wake(None)) => Rest::Wake(None),
    }
}

/// What is wrong with an engine over `staging` places with the receive
/// window `window` under a capability of `max_window`, if anything: a port
/// stages into at most the contract's places; the window is 1 to the
/// capability; the reorder's frames (the window) leave a staging place free.
///
/// Of its `lent` buffers out at once and its port's `frames`: one at least, and no more than
/// there are.
const fn engine_refusal(
    staging: usize,
    window: usize,
    max_window: u16,
    lent: usize,
    frames: usize,
) -> Option<&'static str> {
    if lent == 0 || lent > frames {
        Some("the buffers out at once are 1 to the port's FRAMES")
    } else if staging > PLACES {
        Some("a port stages into at most the contract's PLACES")
    } else if window == 0 || window > max_window as usize {
        Some("the receive window is 1 to the capabilities' rx_block_ack_max_window")
    } else if window >= staging {
        Some("the receive window is below the port's staging places: WINDOW < STAGING")
    } else {
        None
    }
}

/// The receive half's policy values, the composition's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceivePolicy {
    /// How long a data unit may wait for the network, from the moment it
    /// began to wait.
    pub late: Duration,
    /// How long a receive agreement's reorder holds a hole open before it
    /// gives the missing frames up.
    pub gap: Duration,
    /// How many receive agreements one peer may have at once: the banks are
    /// all the peers'.
    pub agreements: BankShare,
    /// The most units the port's ring holds, which the composition builds
    /// it of: what a key's renewal reads at most.
    pub ring: RingUnits,
    /// How long an MSDU in fragments may take from its first to its last
    /// (dot11MaxReceiveLifetime, IEEE Std 802.11-2020, 10.5).
    pub reassembly: Duration,
}

/// How many received units a port's ring holds at most, one at least.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RingUnits(NonZeroU8);

impl RingUnits {
    /// A ring of `UNITS`.
    pub const fn constant<const UNITS: u8>() -> Self {
        Self(
            const {
                match NonZeroU8::new(UNITS) {
                    Some(units) => units,
                    None => panic!("a ring holds a unit at least"),
                }
            },
        )
    }
}

/// The units of one moment that may still lie in the port's ring, one at
/// least: a bound, since the ring says no more than whether it is empty.
///
/// A round takes one unit of the ring at least, staged or dropped by the
/// port, since a place is free at each round's close (the pressure rule
/// keeps one); and the ring gives its units in the order they came. So after
/// as many units as it holds, or as many rounds, nothing of that moment is
/// in it, however busy the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Backlog(NonZeroUsize);

impl Backlog {
    /// Of this moment: what a ring holds at most.
    fn of(ring: RingUnits) -> Self {
        Self(NonZeroUsize::from(ring.0))
    }

    /// What is left after a round that staged `staged` units and left the
    /// ring as `ring` says; `None` when nothing is.
    fn after(self, staged: usize, ring: Ring) -> Option<Self> {
        match ring {
            Ring::Empty => None,
            Ring::Holds => NonZeroUsize::new(self.0.get().saturating_sub(staged.max(1))).map(Self),
        }
    }
}

/// The engine of one interface: `PEERS` peers, at most `LENT` transmit buffers out with
/// the network at once, frames of at most `MSDU` octets behind their Ethernet header, its interface's rights of a layout of a
/// pairwise key place a peer, `GROUPS` group key slots and `AGREEMENTS`
/// receive agreements, a port of `FRAMES` transmit buffers of `BYTES`
/// octets, and the receive window `WINDOW` (16 unless the composition names another, from 1
/// to the port's `rx_block_ack_max_window`; the reorder holds a window of
/// frames, `WINDOW < STAGING`).
pub struct Engine<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> {
    /// The buffers a section grants at most.
    budget: u8,
    /// The most units the port's ring holds.
    ring: RingUnits,
    /// The places, built once.
    places: Places<'id, I, P, PEERS, GROUPS, AGREEMENTS, WINDOW>,
    data: Data,
    queues: TxQueues<PEERS>,
    /// The relations were checked: no engine is built without them.
    _fits: EngineFits,
}

/// What a pass of grants did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Granting {
    /// It granted a buffer at least.
    Granted,
    /// It granted none, and a queue may have one: the budget is spent.
    Owed,
    /// It granted none, and an event frees what waits.
    Nothing,
}

/// The proof that an engine's relations hold, of no size: made only by
/// [`Engine::GEOMETRY`], and held by every engine.
#[derive(Clone, Copy, Debug)]
pub struct EngineFits(());

/// The engine type of a handle's methods.
macro_rules! engine {
    () => {
        Engine<'id, P, I, PEERS, LENT, GROUPS, AGREEMENTS, MSDU, BYTES, FRAMES, WINDOW>
    };
}

/// A station's engine type.
macro_rules! station {
    () => {
        Engine<'id, P, StationRole, 1, LENT, GROUPS, AGREEMENTS, MSDU, BYTES, FRAMES, WINDOW>
    };
}

/// An access point's engine type.
macro_rules! access_point {
    () => {
        Engine<'id, P, AccessPointRole, PEERS, LENT, GROUPS, AGREEMENTS, MSDU, BYTES, FRAMES, WINDOW>
    };
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> engine!()
{
    /// The engine's relations, checked where it is built: a port stages
    /// into at most the contract's places; the receive window is 1 to the
    /// port's `rx_block_ack_max_window`, and the reorder's frames (the
    /// window) leave a staging place free (`WINDOW <= FRAMES < STAGING`).
    pub const GEOMETRY: EngineFits = {
        if let Some(refusal) = engine_refusal(
            P::STAGING,
            WINDOW,
            P::Caps::CAPS.rx_block_ack_max_window,
            LENT,
            FRAMES,
        ) {
            panic!("{}", refusal);
        }
        EngineFits(())
    };

    /// The data's place: what it is now, and the transitions it offers.
    pub fn data(&mut self) -> DataPlace<'_, Self> {
        match self.data {
            Data::Stopped => DataPlace::Stopped(StoppedData(self)),
            Data::Rested => DataPlace::Rested(RestedData(self)),
            Data::Flowing(_) => DataPlace::Flowing(FlowingData(self)),
        }
    }

    /// What is kept of the linked `peer`. Its callers are the views of a linked peer
    /// (`LinkedPeer`, `DrainingTid`, `NamedTid`), made only by
    /// `FlowingData::peer` on flowing data with that peer linked, and
    /// holding the engine by `&mut`: neither the data nor the peer
    /// changes while one lives, so the data is not asked again.
    ///
    /// The `Option` stays: the peers are a sum the plane holds, and the view
    /// reaches one through the whole engine, whose methods (the receive
    /// round, the intake) take it by `&mut self`. Narrowing it in the type
    /// needs the view to hold the linked peer beside the rest of the engine,
    /// a split the methods do not admit. A free peer here is a contract
    /// between this module's views and the table, not a refusal: its callers
    /// do nothing.
    fn kept_mut(&mut self, peer: Peer<PEERS>) -> Option<&mut Kept> {
        Some(&mut self.places.plane.linked_mut(peer)?.kept)
    }

    /// The receive refusals counted so far, for the crate's search.
    #[cfg(test)]
    pub(crate) fn rx_refusals(&self) -> RxRefusals {
        self.places.receive.refusals()
    }

    /// The received units the engine holds: waiting for the network, and
    /// retained by the reorder, for the crate's search.
    #[cfg(test)]
    pub(crate) fn rx_held(&mut self) -> (usize, usize) {
        (
            self.places.receive.waiting(),
            self.places.agreements.retained(),
        )
    }
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> engine!()
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The network has MSDUs.
    pub fn offered<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.intake(turn)
    }

    /// The pump's turn: a round a section owed, or a deadline.
    pub fn round<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let places = self.advance_places(turn);
        earliest(places, self.intake(turn))
    }

    /// The port's transmit facts: each chain's end, then
    /// the places' waits, then the intake.
    pub fn transmitted<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.ended(facts, tbtt, turn);
        let places = self.advance_places(turn);
        earliest(places, self.intake(turn))
    }

    /// The ring has units: one receive round.
    pub fn received<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let rest = self.receive_flowing(turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.advance_places(turn))
    }

    /// The network gave lent units back: one receive round, which takes
    /// them first.
    pub fn returned<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let rest = self.receive_flowing(turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.advance_places(turn))
    }

    /// A receive wake's instant: the pressure episode's bound or the ring's
    /// continuation. One receive round.
    pub fn due<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let rest = self.receive_flowing(turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.advance_places(turn))
    }

    /// End `peer`'s link: the network is told, what is lent for it is nobody's, what the
    /// port holds of it and no chain carries is withdrawn, and its entry is free.
    fn unlink<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R,
        E: EventSink<DataEvent>,
        C,
        D: BackoffSource,
    >(
        &mut self,
        peer: Peer<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        turn.network.left(peer);
        self.queues.left(peer);
        self.disown(peer, turn.port);
        self.forget_fragments(peer);
        // A chain on the air settles at its end, its frames leaving without
        // a lesson.
        self.places.plane.stop(peer, turn.port, turn.events);
    }

    /// What is lent for `peer` is nobody's: each buffer is free as it comes back.
    fn disown(&self, peer: Peer<PEERS>, port: &mut P) {
        for tid in WmmUserPriority::ALL {
            port.disown(QueueId::new(peer, tid));
        }
    }

    /// Link the free `peer` as `link` says: a copy into the plane once an
    /// association.
    fn link<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        peer: Peer<PEERS>,
        link: NewLink<P::Link<I>>,
        carrying: Carrying,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let kept = Kept {
            carriage: Carriage::new(carrying, turn.now),
            hold: Hold::Nothing,
            accepted: RxDuplicateFilter::new(),
            heard: turn.now,
            told: PowerTold::Nothing,
        };
        let ampdu = turn.port.ampdu_capabilities();
        let station = link.data.header.receiver();
        self.places.plane.link(peer, link, ampdu, kept);
        turn.network.linked(peer, station);
        self.intake(turn)
    }

    /// End `peer`'s receive agreements: what they retain goes back
    /// undelivered. Its caller opens a receive round after it.
    fn end_agreements<N, R, E, C, D>(
        &mut self,
        peer: Peer<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        let Places {
            receive,
            agreements,
            ..
        } = &mut self.places;
        receive.end_agreements(turn.port, agreements, peer, turn.now);
    }

    /// `peer`'s key is about to be replaced: its receive agreements retain
    /// nothing any more, and what they did goes to the network in its order,
    /// under that key's numbers.
    fn give_up_holes<N: Network<P::Room, P::Lent, PEERS, MSDU>, R, E, C: Told<'id>, D>(
        &mut self,
        peer: Peer<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        let Places {
            plane,
            receive,
            agreements,
            keys,
            groups,
            ..
        } = &mut self.places;
        let senders = Senders {
            data: self.data,
            plane,
            keys,
            groups,
        };
        agreements.give_up_holes(peer.0, &mut ());
        receive.deliver_released(
            turn.port,
            agreements,
            turn.network,
            turn.told,
            senders,
            turn.now,
        );
    }

    /// Take the network's answers, in their order: a frame it wrote is laid, a buffer it
    /// did not use is free.
    ///
    /// Asked in every state of the data: a buffer comes back after its link ended, or the
    /// data, and then it is nobody's and its frame is lost.
    ///
    /// Longest run: an answer a buffer out, `LENT` at most.
    fn answers<N: Network<P::Room, P::Lent, PEERS, MSDU>, R, E: EventSink<DataEvent>, C, D>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        while let Some(answer) = turn.network.answer() {
            let (peer, priorities, room, said) = answer.into_parts();
            let Said::Written { payload, more } = said else {
                turn.port.unused(room);
                continue;
            };
            let Places { plane, keys, .. } = &mut self.places;
            let laid = plane.lay::<I, _, MSDU, BYTES, FRAMES>(
                turn.port,
                room,
                payload,
                turn.now,
                |peer| peer.slot(keys).transmit(),
            );
            match laid {
                Ok(()) => {}
                Err(NotLaid::Refused(reason)) => {
                    report(turn.events, || DataEvent::MsduRefused(reason));
                }
                Err(NotLaid::Disowned) => {
                    report(turn.events, || DataEvent::DataLost(DataLoss::LeftBehind));
                }
            }
            // Also of a buffer that is nobody's: its key was removed, and its link holds. A
            // link that began since finds a bit too many at most.
            if more == More::Yes && self.places.plane.linked(peer).is_some() {
                for priority in priorities.each() {
                    self.queues.wait(peer, priority);
                }
            }
        }
    }

    /// Take what the network raised. A bit for a peer
    /// without a link is dropped, as every bit is while the data is stopped.
    fn raises<N: Network<P::Room, P::Lent, PEERS, MSDU>, R, E, C, D>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        for raised in turn.network.raised().each() {
            let (peer, asked) = (raised.peer(), raised.tid());
            if self.places.plane.linked(peer).is_none() {
                continue;
            }
            self.queues.wait(peer, asked);
        }
    }

    /// The queues that ask for a turn: their data goes, and something waits for one that may
    /// be lent a buffer, or a frame of it is being written or waits in the port.
    fn asking(&self, port: &P) -> QueueSet<PEERS> {
        let going = self.going();
        let mut asking = QueueSet::EMPTY;
        for queue in self.waiting(|peer| going.has(peer)).each() {
            if self.takes_grants(going, queue) {
                asking.insert(queue);
            }
        }
        for peer in Peer::every().filter(|peer| going.has(*peer)) {
            for tid in WmmUserPriority::ALL {
                let queue = QueueId::new(peer, tid);
                let now = port.queue(queue);
                if now.waiting().get() != 0 || now.lent.get() != 0 {
                    asking.insert(queue);
                }
            }
        }
        asking
    }

    /// The queues something waits for, of the peers `goes` names: each priority the
    /// network asked for goes the way admission control and its link give it now. One whose
    /// category is closed, and every lower one, has no queue: it waits until that opens,
    /// or ends by its age where it lies.
    fn waiting(&self, goes: impl Fn(Peer<PEERS>) -> bool) -> QueueSet<PEERS> {
        let mut waiting = QueueSet::EMPTY;
        for asked in self.queues.waits().each() {
            let peer = asked.peer();
            if goes(peer)
                && let Some(tid) = self.places.plane.tid(peer, asked.tid())
            {
                waiting.insert(QueueId::new(peer, tid));
            }
        }
        waiting
    }

    /// The priorities the network asked for that go to `queue` now.
    fn asked_of(&self, queue: QueueId<PEERS>) -> Priorities {
        let peer = queue.peer();
        WmmUserPriority::ALL
            .into_iter()
            .filter(|asked| self.queues.waits().has(QueueId::new(peer, *asked)))
            .filter(|asked| self.places.plane.tid(peer, *asked) == Some(queue.tid()))
            .fold(Priorities::EMPTY, Priorities::with)
    }

    /// One receive round over the port, as `flow` says: a stopping round takes
    /// nothing and sends back what waits. A Block Ack Action of a peer the
    /// controller `verified` is offered to the agreements first.
    fn receive_round<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R,
        E,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        flow: Flow,
        verified: Option<(Peer<PEERS>, BlockAckAction)>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rounded {
        let Places {
            plane,
            receive,
            agreements,
            keys,
            groups,
            ..
        } = &mut self.places;
        let links = Links {
            flow,
            verified,
            senders: Senders {
                data: self.data,
                plane,
                keys,
                groups,
            },
            agreements,
        };
        receive.round(turn.port, turn.network, turn.told, turn.now, links)
    }

    /// `peer`'s link ended: its pairwise key leaves, once its air is quiet,
    /// and a key that waited does not come, which is told at once. A station's
    /// group keys, which its link brought, are removed; an access point's are
    /// its network's, and outlive a client's link.
    fn end_keys<N, R, E, C: Told<'id>, D>(
        &mut self,
        peer: Peer<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        match peer.slot(&mut self.places.keys).next(None) {
            Asked::Dropped => turn.told.key_ended(peer, KeyWritten::Removed),
            Asked::Nothing | Asked::Waits => {}
        }
        if I::ROLE == VifRole::Station {
            for group in &mut self.places.groups {
                if let GroupNow::Installed(live) = group.now() {
                    live.remove(turn.port, |_key| {});
                }
            }
        }
    }

    /// What `peer` began in fragments goes on with nothing: its link ends, or
    /// its key is removed. An installation needs no such call: what began
    /// while no key was installed has unprotected parts alone, with which no
    /// protected one goes on.
    fn forget_fragments(&mut self, peer: Peer<PEERS>) {
        if let Some(link) = self.places.plane.link_of(peer) {
            self.places.receive.forget_fragments(link.header.receiver());
        }
    }

    /// A receive round of flowing data; stopped data reads nothing, the
    /// ring's units being the port's until its stop.
    fn receive_flowing<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R,
        E,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        match self.data {
            Data::Flowing(_) => self.receive_round(Flow::Flowing, None, turn).rest,
            Data::Stopped | Data::Rested => Rest::Wake(None),
        }
    }

    /// A pairwise key is to be replaced: read what the ring holds now, so that what
    /// came under it is still judged by its numbers. Afterwards such a frame is
    /// refused ([`RxRefusal::EarlierKey`]), which keeps the two keys apart and loses
    /// the frame.
    ///
    /// What lands meanwhile is not waited for ([`Backlog`]).
    ///
    /// Longest run: `ring` units and one round's staging places more.
    fn read_out<N: Network<P::Room, P::Lent, PEERS, MSDU>, R, E, C: Told<'id>, D: BackoffSource>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let mut backlog = Backlog::of(self.ring);
        loop {
            let round = self.receive_round(Flow::Flowing, None, turn);
            match backlog.after(round.staged, round.ring) {
                Some(left) => backlog = left,
                None => return round.rest,
            }
        }
    }

    /// The places' waits: the gate's closing polled, the key that waits
    /// written ([`Self::write_waiting`]).
    fn advance_places<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        if let Data::Flowing(_) = self.data
            && let GateNow::Closing(closing) = self.places.gate.now()
            && closing
                .poll(turn.port, turn.now, &mut Tbtt::of(&mut *turn.told))
                .is_ok()
        {
            turn.told.gate_closed();
        }
        self.write_waiting(turn).unwrap_or(Rest::Wake(None))
    }

    /// Each key's write that waits, once its peer's air is quiet, and its end
    /// told; `None` when nothing was written. A key that leaves
    /// for another is told once, as the other is installed. A frame of a key that is
    /// gone may land later: the port says so of it. A removal is followed by a round,
    /// whose rest is the answer.
    fn write_waiting<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Option<Rest> {
        let Data::Flowing(_) = self.data else {
            return None;
        };
        let mut rest: Option<Rest> = None;
        for peer in Peer::every() {
            if peer.entry(&self.places.keys).is() != KeyIs::Writing || !quiet(turn.port, peer) {
                continue;
            }
            let mut last = None;
            // A removal and the next key's installation at most.
            for _ in 0..2 {
                let Some(written) = peer.slot(&mut self.places.keys).write(turn.port) else {
                    break;
                };
                // What the port holds unpublished was written under the old
                // key: it takes the numbers of the one that replaces it, or is
                // withdrawn, its numbers back. Nothing is published between a
                // removal and the installation after it.
                let next = peer.entry(&self.places.keys).is();
                match (last, written, next) {
                    (None, KeyWritten::Removed, KeyIs::Writing) => {}
                    (Some(KeyWritten::Removed), KeyWritten::Installed, _) => {
                        self.rekeyed(peer, turn.port, turn.events);
                    }
                    _ => self.keyed(peer, turn.port, turn.events),
                }
                last = Some(written);
            }
            if let Some(written) = last {
                let after = match written {
                    KeyWritten::Removed => self.receive_flowing(turn),
                    KeyWritten::Installed => Rest::Wake(None),
                };
                rest = Some(rest.map_or(after, |before| earliest(before, after)));
                turn.told.key_ended(peer, written);
            }
        }
        rest
    }

    /// The intake: take the network's answers and what it raised, level the accounts of the
    /// air among those that ask ([`TxQueues::level`]) and grant buffers, until
    /// it grants none, then publish; again while a publication did something. A round is owed
    /// when the budget ran out with more to grant.
    ///
    /// What the network answers in the turn is laid before the publication, so a chain is as
    /// long as what waits lets it be; an answer that comes later is waited for by nobody.
    ///
    /// Longest run: `LENT` + budget lays, the budget's grants, a publication a hardware
    /// queue (a chain is on the air until its end, which no pass brings), and a drop a
    /// frame that waited since before the turn.
    fn intake<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.tell_drained(turn.port, turn.told);
        let mut budget = self.budget;
        loop {
            let granted = loop {
                self.answers(turn);
                self.raises(turn);
                self.queues.level(self.asking(turn.port));
                match self.grants(turn, &mut budget) {
                    Granting::Granted => {}
                    ended => break ended,
                }
            };
            if self.publish(turn) == Publishing::Nothing {
                break match granted {
                    Granting::Owed => Rest::Round,
                    Granting::Granted | Granting::Nothing => Rest::Wake(None),
                };
            }
        }
    }

    /// The peers whose data goes: linked, not held, no write of their key
    /// waiting for the air.
    fn going(&self) -> PeerSet<PEERS> {
        let mut going = PeerSet::EMPTY;
        for peer in Peer::every() {
            if let Some(linked) = self.places.plane.linked(peer)
                && linked.kept.carriage == Carriage::Carrying
                && peer.entry(&self.places.keys).is() != KeyIs::Writing
            {
                going.insert(peer);
            }
        }
        going
    }

    /// Whether `queue`'s intake waits for a number the controller names.
    fn named(&self, queue: QueueId<PEERS>) -> bool {
        let linked = self.places.plane.linked(queue.peer());
        linked.is_some_and(|linked| linked.kept.hold.tid() == Some(queue.tid()))
    }

    /// Whether `queue` is one that buffers are granted for: its peer's data is one that is
    /// `going`, its TID is not named, and a protected link has its key.
    fn takes_grants(&self, going: PeerSet<PEERS>, queue: QueueId<PEERS>) -> bool {
        let peer = queue.peer();
        // A peer whose data waits is lent nothing, nor a TID that is named:
        // its list empties.
        let keyed = self.places.plane.link_of(peer).is_some_and(|link| {
            link.header.protection() != LinkProtection::Ccmp
                || peer.entry(&self.places.keys).is() == KeyIs::Installed
        });
        going.has(peer) && !self.named(queue) && keyed
    }

    /// How long the front of `queue`'s next frame is, when a buffer may be granted for it:
    /// it is one that takes grants, and the plane lends for it ([`DataPlane::may_lend`]).
    ///
    /// **A buffer is lent past the frames of a queue that had more air.** A peer whose frames
    /// miss keeps them in the port through all their attempts, and would hold its category's
    /// other peers as long. Such a loan leaves `LENT` buffers free, as many as are ever lent
    /// at once: a higher category that asks finds a whole loan, or finds it taken by others'
    /// first publications, as it would without this. A port of no more buffers than `LENT`
    /// lends none so.
    fn grantable(
        &self,
        port: &P,
        going: PeerSet<PEERS>,
        queue: QueueId<PEERS>,
    ) -> Option<FrontLength> {
        if !self.takes_grants(going, queue) {
            return None;
        }
        let bars = |other: QueueId<PEERS>| {
            let past = || self.queues.had_less(queue, other) && free(port) > LENT;
            going.has(other.peer()) && !past()
        };
        self.places.plane.may_lend(port, bars, queue).ok()
    }

    /// Grant the network buffers for what waits, a grant against the `budget`: of the
    /// queues that may have one, the one the air is owed to, as many as its next
    /// publication still takes, then the next. The first grant takes the queue's bits.
    ///
    /// At most `LENT` buffers are out at once, those of links that ended among them.
    fn grants<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
        budget: &mut u8,
    ) -> Granting {
        // Stopped data grants nothing, and the gate's closing stops the
        // intake.
        if !matches!(self.data, Data::Flowing(_)) || self.places.gate.is() == GateIs::Closing {
            return Granting::Nothing;
        }
        let going = self.going();
        let mut done = Granting::Nothing;
        let mut among = self.waiting(|peer| going.has(peer));
        while let Some(queue) = self.queues.least_air(among) {
            among.remove(queue);
            let priorities = self.asked_of(queue);
            // Each turn of it lends a buffer or gives a held client's up; the queue's next
            // publication bounds it.
            while let Some(front) = self.grantable(turn.port, going, queue) {
                if *budget == 0 {
                    // Of a run that began, the last answer says whether more waits.
                    return match done {
                        Granting::Granted => done,
                        Granting::Owed | Granting::Nothing => Granting::Owed,
                    };
                }
                if turn.port.rooms_out().get() >= LENT {
                    return done;
                }
                let Ok(room) = turn.port.lend(queue, front) else {
                    if give_up_held(turn.port, &self.places.plane, turn.events) {
                        continue;
                    }
                    return done;
                };
                *budget = budget.saturating_sub(1);
                self.queues.granted(queue.peer(), priorities);
                turn.network
                    .grant(Grant::new(queue.peer(), priorities, room));
                done = Granting::Granted;
            }
        }
        done
    }

    /// Publish each access category's lists whose hardware queue is free:
    /// what it did.
    fn publish<N, R: Rates<'id, P::Caps>, E: EventSink<DataEvent>, C, D: BackoffSource>(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Publishing {
        if !matches!(self.data, Data::Flowing(_)) {
            return Publishing::Nothing;
        }
        let going = self.going();
        let Places { plane, gate, .. } = &mut self.places;
        let GateNow::Open(gate) = gate.now() else {
            return Publishing::Nothing;
        };
        let queues = &self.queues;
        plane.publish(
            turn.port,
            &gate,
            |peer| going.has(peer),
            |among| queues.least_air(among),
            Starting {
                now: turn.now,
                rates: &mut Planned(&mut *turn.rates),
                draws: turn.draws,
            },
            turn.events,
        )
    }

    /// Settle every chain the port ended, and serve the port's transmit
    /// facts.
    fn ended<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        facts: TxFacts,
        tbtt: Signal,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        // Stopped data reads no end: what was on the air at its stop is the
        // port's, settled at the radio's stop.
        if !matches!(self.data, Data::Flowing(_)) {
            return;
        }
        let plane = &mut self.places.plane;
        // A chain a hardware queue at most.
        for _ in WmmAccessCategory::ALL {
            let mut rates = Planned(&mut *turn.rates);
            let Some(ended) = plane.completed(turn.port, turn.now, &mut rates, turn.events) else {
                break;
            };
            if let Some(lesson) = ended.lesson {
                turn.rates.learn(ended.queue.peer(), lesson, turn.now);
            }
            self.queues.charge(ended.queue, ended.cost);
        }
        // A hardware queue may be free again.
        turn.port
            .serve(facts, tbtt, turn.now, &mut Tbtt::of(&mut *turn.told));
    }

    /// The transmit key of `peer`'s link changed: what the port holds,
    /// written under the old one, is withdrawn, no chain of it on the air
    /// since the write waited.
    fn keyed<E: EventSink<DataEvent>>(&mut self, peer: Peer<PEERS>, port: &mut P, events: &mut E) {
        // What is being written goes under no key any more.
        self.disown(peer, port);
        for tid in WmmUserPriority::ALL {
            self.left_behind(QueueId::new(peer, tid), port, events);
        }
    }

    /// Withdraw what waits in `queue`, which goes under no key any more.
    fn left_behind<E: EventSink<DataEvent>>(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        events: &mut E,
    ) {
        let went = withdraw_queue(queue, port, events);
        let plane = &mut self.places.plane;
        // A number never transmitted named nothing to anyone: the
        // TID's counter goes back to the oldest of them, when they are
        // its last draws. A named TID's list holds nothing of it, so
        // nothing sets it back below its told number.
        plane.rewind(queue, |next| went.rewind_to(next));
        // A number that was transmitted was seen: the window moves past
        // it and a BlockAckReq to its new head is owed.
        if went.transmitted {
            plane.rehead(queue);
        }
    }

    /// `peer`'s pairwise key was replaced, no chain of it on the air: what the
    /// port holds of it, written under the old one, takes the new one's numbers
    /// ([`DataPlane::renumber`]), whatever chain of another peer is on the air.
    /// What finds no number is withdrawn.
    fn rekeyed<E: EventSink<DataEvent>>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) {
        for tid in WmmUserPriority::ALL {
            let queue = QueueId::new(peer, tid);
            let renumbered = match peer.slot(&mut self.places.keys).air() {
                KeyAir::Quiet(Some(numbers)) => {
                    self.places.plane.renumber(queue, port, numbers, events)
                }
                KeyAir::Quiet(None) | KeyAir::Waits => Err(NotRenumbered),
            };
            if let Err(NotRenumbered) = renumbered {
                self.left_behind(queue, port, events);
            }
        }
    }

    /// Take the next number of `peer`'s link's own space.
    fn own_number(&mut self, peer: Peer<PEERS>) -> Option<SequenceNumber> {
        self.places.plane.number(peer, LinkSpace::Station)
    }

    /// Name `tid` of `peer`'s link: its intake waits from now.
    ///
    /// # Errors
    ///
    /// The link has no sequence space per TID; nothing changed.
    fn name_tid(&mut self, peer: Peer<PEERS>, tid: WmmUserPriority) -> Result<(), NoSpace> {
        match self.places.plane.linked_mut(peer) {
            Some(linked) if linked.numbers.qos() => {
                linked.kept.hold = Hold::Draining(tid);
                Ok(())
            }
            _ => Err(NoSpace),
        }
    }

    /// Tell each draining TID whose list in the port is empty its number
    /// ([`Told::tid_named`]).
    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        if !matches!(self.data, Data::Flowing(_)) {
            return;
        }
        for peer in Peer::<PEERS>::every() {
            let Some(linked) = self.places.plane.linked_mut(peer) else {
                continue;
            };
            let Hold::Draining(tid) = linked.kept.hold else {
                continue;
            };
            // None of its numbers waits in the port or is on the air.
            // What is being written for it takes the next ones.
            let now = port.queue(QueueId::new(peer, tid));
            if now.laid.get() != 0 || now.lent.get() != 0 {
                continue;
            }
            let number = linked.numbers.next(tid);
            linked.kept.hold = Hold::Named(tid, number);
            told.tid_named(peer, tid, number);
        }
    }
}
/// What the data is now: a view of the engine's own place, lent for the
/// step.
pub enum DataPlace<'a, E> {
    /// The data is stopped: its places rest at the radio's stop.
    Stopped(StoppedData<'a, E>),
    /// The places rest: the data may flow. No key, agreement or link of an
    /// earlier run is left.
    Rested(RestedData<'a, E>),
    /// The data flows: its peers and its gate.
    Flowing(FlowingData<'a, E>),
}

/// The stopped data's handle.
pub struct StoppedData<'a, E>(&'a mut E);

/// The handle of data whose places rest.
pub struct RestedData<'a, E>(&'a mut E);

/// The flowing data's handle.
pub struct FlowingData<'a, E>(&'a mut E);

/// What a peer's place is now.
pub enum PeerPlace<'a, E, const PEERS: usize> {
    /// It has no link.
    Free(FreePeer<'a, E, PEERS>),
    /// It has one.
    Linked(LinkedPeer<'a, E, PEERS>),
}

/// A free peer's handle.
pub struct FreePeer<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// A linked peer's handle.
pub struct LinkedPeer<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// What a linked peer's named TID is now: one TID at a time is named.
pub enum NamePlace<'a, E, const PEERS: usize> {
    /// No TID is named: one may be.
    Unnamed(UnnamedTids<'a, E, PEERS>),
    /// A TID was named: its intake waits, and its number is told
    /// ([`Told::tid_named`]) once the port's places hold nothing of it.
    Draining(DrainingTid<'a, E, PEERS>),
    /// Its number was told: its intake waits for the agreement's start on
    /// it or for the controller's release.
    Named(NamedTid<'a, E, PEERS>),
}

/// The handle of a link with no TID named.
pub struct UnnamedTids<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// The handle of a named TID whose number is not told yet.
pub struct DrainingTid<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
    tid: WmmUserPriority,
}

/// The handle of a named TID whose number was told.
pub struct NamedTid<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
    tid: WmmUserPriority,
    number: SequenceNumber,
}

/// A reply the receive agreements owe, lent the controller's step.
pub struct RxReply<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    reply: RxBlockAckReply,
    lane: RxLane<PEERS>,
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RxReply<'_, engine!(), PEERS>
{
    /// The Action body to send.
    pub const fn body(&self) -> &[u8] {
        self.reply.body()
    }

    /// The reply went: it is owed no more.
    pub fn sent(self) {
        self.engine.places.agreements.sent(self.lane);
    }
}

/// What a linked peer's key place is now.
pub enum KeyPlace<'a, E, const PEERS: usize> {
    /// Empty, and no write waits: a key may be installed.
    Empty(EmptyKey<'a, E, PEERS>),
    /// A key is installed, and no write waits: it may be renewed or removed.
    Installed(InstalledKey<'a, E, PEERS>),
    /// A key's write (its installation, its renewal or its removal) waits for
    /// the peer's air; it ends in [`Told::key_ended`].
    Writing(WritingKey<'a, E>),
}

/// What the station's group key of one key ID is now.
pub enum GroupKeyPlace<'a, 'id, E> {
    /// None is installed, and a slot is empty: one may be.
    Empty(EmptyGroupKey<'a, 'id>),
    /// None is installed, and every slot holds a key of another ID: one of
    /// them is removed first.
    Full,
    /// It is installed.
    Installed(InstalledGroupKey<'a, E>),
}

/// The handle of a group key that is not installed: the contract's proof of
/// an empty slot.
pub struct EmptyGroupKey<'a, 'id> {
    slot: EmptyGroup<'a, 'id, StationRole, GroupKey>,
    key_id: GroupKeyId,
}

/// The handle of an installed group key.
pub struct InstalledGroupKey<'a, E> {
    engine: &'a mut E,
    key_id: GroupKeyId,
}

/// The empty key place's handle.
pub struct EmptyKey<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// The handle of the place of an installed key.
pub struct InstalledKey<'a, E, const PEERS: usize> {
    engine: &'a mut E,
    peer: Peer<PEERS>,
}

/// The handle of a key's place whose write waits: it offers no transition.
pub struct WritingKey<'a, E>(PhantomData<&'a mut E>);

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> FlowingData<'a, engine!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The receive refusals counted so far, by reason.
    pub fn refusals(&self) -> RxRefusals {
        self.0.places.receive.refusals()
    }

    /// `peer`'s place.
    pub fn peer(&mut self, peer: Peer<PEERS>) -> PeerPlace<'_, engine!(), PEERS> {
        let engine = &mut *self.0;
        if engine.places.plane.linked(peer).is_some() {
            PeerPlace::Linked(LinkedPeer { engine, peer })
        } else {
            PeerPlace::Free(FreePeer { engine, peer })
        }
    }

    /// Lend the gate's view and the port to `act`, then make the intake's
    /// pass, in which what `act` let go goes: what `act` answered, and the
    /// pass's rest. `act` opens the shut gate by the controller's half of
    /// the run, begins an open gate's closing, which ends in
    /// [`Told::gate_closed`], or makes a retune's request under the shut
    /// gate.
    pub fn gate<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
        O,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
        act: impl FnOnce(GateNow<'_, 'id>, &mut P) -> O,
    ) -> (O, Rest) {
        let engine = &mut *self.0;
        let answer = act(engine.places.gate.now(), turn.port);
        (answer, engine.intake(turn))
    }

    /// Stop the data, as the installation machine asks, at once: every
    /// link ends, what is lent for it is nobody's and what the port holds of it
    /// on a free hardware queue is withdrawn, what waits for the network
    /// and what the reorder retains go back. Nothing waits for the air: a
    /// chain on it stays the port's, which the radio's stop ends; the gate
    /// and a key's change that waits stay as they are. The places rest at
    /// the radio's stop ([`StoppedData::rest`]).
    pub fn stop<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) {
        let engine = self.0;
        for peer in Peer::<PEERS>::every() {
            if engine.places.plane.linked(peer).is_some() {
                engine.unlink(peer, turn);
            }
        }
        // What waited for the network and what the reorder retains go back;
        // the ring's units stay the port's, for its stop.
        let _: Rounded = engine.receive_round(Flow::Stopping, None, turn);
        engine.data = Data::Stopped;
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> LinkedPeer<'a, engine!(), PEERS>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// End the link: what waits for it is the network's to end, and its keys end with it.
    /// The group's are removed at once; the pairwise key is, once nothing
    /// written under it is on the air ([`Told::key_ended`] with
    /// [`KeyWritten::Removed`]), its frames refused from now on, also those still in
    /// the ring. A link made anew finds no
    /// key of this one: whoever has the last network's group key, which is
    /// each of its clients, is not heard on the next.
    pub fn unlink<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        engine.end_agreements(peer, turn);
        engine.unlink(peer, turn);
        engine.end_keys(peer, turn);
        // Each of these opens a receive round.
        let received = match engine.write_waiting(turn) {
            Some(rest) => rest,
            None => engine.receive_flowing(turn),
        };
        let places = engine.advance_places(turn);
        earliest(earliest(received, places), engine.intake(turn))
    }

    /// Change the linked entry, then run a receive round (a hold or its
    /// release changes what the units that wait may do: a held link's are
    /// refused at the head, and the head's bound stays armed) and the
    /// intake. The handle borrows the engine, so the peer is linked while
    /// the handle lives.
    fn change<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
        change: impl FnOnce(&mut Kept),
    ) -> Rest {
        if let Some(kept) = self.engine.kept_mut(self.peer) {
            change(kept);
        }
        let received = self.engine.receive_flowing(turn);
        let places = self.engine.advance_places(turn);
        earliest(earliest(received, places), self.engine.intake(turn))
    }

    /// Hold the link's data.
    pub fn hold<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let now = turn.now;
        self.change(turn, |kept| kept.carriage.hold(now))
    }

    /// Let it go again.
    pub fn release<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        self.change(turn, |kept| kept.carriage = Carriage::Carrying)
    }

    /// Whether data waits for the peer: at the network, in a buffer being written, or in
    /// the port, not on the air: what an access point's beacon says of a client
    /// that sleeps. It is read from the bits and the lists and kept beside none.
    pub fn buffered(&self, port: &P) -> BufferedTraffic {
        let here = |tid: WmmUserPriority| {
            let now = port.queue(QueueId::new(self.peer, tid));
            now.waiting().get() != 0 || now.lent.get() != 0
        };
        if self.engine.queues.waits().of(self.peer) || WmmUserPriority::ALL.into_iter().any(here) {
            BufferedTraffic::Buffered
        } else {
            BufferedTraffic::Clear
        }
    }

    /// The BlockAckReq owed for `tid`, to its window's head: the plane's
    /// window holds the debt.
    pub fn bar_owed(&mut self, tid: WmmUserPriority) -> Option<SequenceNumber> {
        let queue = QueueId::new(self.peer, tid);
        self.engine.places.plane.bar_owed(queue)
    }

    /// The BlockAckReq owed for `tid` went: it is owed no more.
    pub fn bar_sent(&mut self, tid: WmmUserPriority) {
        let queue = QueueId::new(self.peer, tid);
        self.engine.places.plane.bar_sent(queue);
    }

    /// The TID's transmit agreement ended.
    pub fn tx_agreement_ended<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let engine = &mut *self.engine;
        let queue = QueueId::new(self.peer, tid);
        engine.places.plane.agreement(queue, None);
        engine.intake(turn)
    }

    /// The key's place.
    pub fn key(&mut self) -> KeyPlace<'_, engine!(), PEERS> {
        let (engine, peer) = (&mut *self.engine, self.peer);
        match peer.entry(&engine.places.keys).is() {
            KeyIs::Empty => KeyPlace::Empty(EmptyKey { engine, peer }),
            KeyIs::Installed => KeyPlace::Installed(InstalledKey { engine, peer }),
            KeyIs::Writing => KeyPlace::Writing(WritingKey(PhantomData)),
        }
    }

    /// A Block Ack Action of the peer the controller took from a
    /// protected frame ([`Told::frame`]) and verified: the agreements take
    /// it in one receive round, in which what it released is delivered. The
    /// engine has no key of management frames, so on a link that protects
    /// them ([`PeerLink::management`](crate::plane::PeerLink::management))
    /// this is an Action's one way to the agreements.
    pub fn verified_action<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        &mut self,
        action: BlockAckAction,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Rounded { rest, .. } =
            self.engine
                .receive_round(Flow::Flowing, Some((self.peer, action)), turn);
        // A wait the round ended (the air quiet for a key) advances.
        earliest(rest, self.engine.advance_places(turn))
    }

    /// Take the next number of the link's own space, for a frame of the
    /// controller that carries it (management, EAPOL, a non-QoS BSS's data).
    /// `None` never for a linked peer's handle, which borrows the engine.
    pub fn own_number(&mut self) -> Option<SequenceNumber> {
        self.engine.own_number(self.peer)
    }

    /// The place of the link's named TID.
    pub fn naming(&mut self) -> NamePlace<'_, engine!(), PEERS> {
        let hold = self
            .engine
            .kept_mut(self.peer)
            .map_or(Hold::Nothing, |kept| kept.hold);
        let (engine, peer) = (&mut *self.engine, self.peer);
        match hold {
            Hold::Nothing => NamePlace::Unnamed(UnnamedTids { engine, peer }),
            Hold::Draining(tid) => NamePlace::Draining(DrainingTid { engine, peer, tid }),
            Hold::Named(tid, number) => NamePlace::Named(NamedTid {
                engine,
                peer,
                tid,
                number,
            }),
        }
    }

    /// The reply the receive agreements owe the peer (an ADDBA Response
    /// or a DELBA body), when they owe one: the controller sends it, then
    /// says so ([`RxReply::sent`]).
    pub fn rx_reply(&mut self) -> Option<RxReply<'_, engine!(), PEERS>> {
        let (lane, reply) = self.engine.places.agreements.next_reply(self.peer.0)?;
        Some(RxReply {
            engine: &mut *self.engine,
            reply,
            lane,
        })
    }

    /// The link's state, for the crate's search.
    #[cfg(test)]
    pub(crate) fn is_held(&mut self) -> bool {
        self.engine
            .kept_mut(self.peer)
            .is_some_and(|kept| kept.carriage.is() == Carrying::Held)
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> UnnamedTids<'a, engine!(), PEERS>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Name `tid`: its intake waits from now, and its number is told
    /// ([`Told::tid_named`]) once the port's places hold nothing of it, at
    /// once when they hold nothing now. The number is not taken: the TID's
    /// first data MPDU after carries it.
    ///
    /// # Errors
    ///
    /// The link has no TID's space: its peer did not negotiate QoS. Nothing
    /// changed.
    pub fn name<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Result<Rest, NoSpace> {
        let Self { engine, peer } = self;
        engine.name_tid(peer, tid)?;
        Ok(engine.intake(turn))
    }
}
impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> DrainingTid<'a, engine!(), PEERS>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The named TID.
    pub const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    /// The controller releases the name before its number was told: the
    /// TID's intake goes on.
    pub fn release<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        unhold(self.engine, self.peer, turn)
    }
}
impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> NamedTid<'a, engine!(), PEERS>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The named TID.
    pub const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    /// The number told: the one its next data MPDU carries.
    pub const fn number(&self) -> SequenceNumber {
        self.number
    }

    /// The controller releases the name (the exchange that carried the
    /// number was refused or failed): the TID's intake goes on, its first
    /// data MPDU carrying the number.
    pub fn release<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        unhold(self.engine, self.peer, turn)
    }

    /// The named TID's transmit agreement is operational with a window of
    /// `size`, 1 to 64. Its head is the number told: the ADDBA Request's
    /// Starting Sequence Number, which the peer counts from (IEEE Std
    /// 802.11-2020, 10.25.2). The name's hold ends.
    pub fn tx_agreement<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        size: u16,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self {
            engine,
            peer,
            tid,
            number,
        } = self;
        let window = TxWindow::new(number, size);
        engine
            .places
            .plane
            .agreement(QueueId::new(peer, tid), Some(window));
        unhold(engine, peer, turn)
    }
}

/// A name's hold ends: the TID's intake goes on.
fn unhold<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    N: Network<P::Room, P::Lent, PEERS, MSDU>,
    R: Rates<'id, P::Caps>,
    E: EventSink<DataEvent>,
    C: Told<'id>,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
    D: BackoffSource,
>(
    engine: &mut engine!(),
    peer: Peer<PEERS>,
    turn: &mut Turn<'_, P, N, R, E, C, D>,
) -> Rest
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    if let Some(kept) = engine.kept_mut(peer) {
        kept.hold = Hold::Nothing;
    }
    engine.intake(turn)
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> RestedData<'a, engine!()>
{
    /// The data of the interface at `own` flows: the frames to it are read,
    /// at an access point a stranger's too.
    pub fn flows(self, own: IndividualAddress) -> FlowingData<'a, engine!()> {
        let engine = self.0;
        engine.data = Data::Flowing(own);
        FlowingData(engine)
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> StoppedData<'a, engine!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The radio stopped: every place rests by the radio's `Stopped`,
    /// lent, in place. Each chain the stop ended is settled, its frames
    /// lost with their fate unknown, and every frame the port holds is
    /// withdrawn ([`DataLoss::LeftBehind`]); a key's, a receive agreement's
    /// and the gate's places rest, the gate shut. Nothing is refused.
    pub fn rest<E: EventSink<DataEvent>>(
        self,
        stopped: &Stopped<'id>,
        port: &mut P,
        events: &mut E,
    ) {
        let engine = self.0;
        rest_port::<P, E, PEERS, BYTES, FRAMES>(port, events);
        let places = &mut engine.places;
        for key in &mut places.keys {
            key.rest(stopped);
        }
        for group in &mut places.groups {
            group.rest(stopped, |_key| {});
        }
        places.agreements.rest(stopped);
        places.rule.rest(stopped);
        places.gate.rest(stopped);
        engine.data = Data::Rested;
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> FreePeer<'a, station!(), 1>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the access point: the plane takes the link's data state, the
    /// entry the port's link and the numbers. While the gate is open its data
    /// goes from this call on, or waits, as `carrying` says.
    pub fn link<
        N: Network<P::Room, P::Lent, 1, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        link: StationLink<P::Caps, P::Link<StationRole>>,
        carrying: Carrying,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        let StationLink { bss, link } = link;
        engine.places.plane.join(bss);
        engine.link(peer, link, carrying, turn)
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> FreePeer<'a, access_point!(), PEERS>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the client; its data goes from this call on, or waits, as
    /// `carrying` says.
    pub fn link<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        link: NewLink<P::Link<AccessPointRole>>,
        carrying: Carrying,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        engine.link(peer, link, carrying, turn)
    }
}

/// The station's group keys.
impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> LinkedPeer<'a, station!(), 1>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The group key of `key_id`: at most one is installed of an ID, so a
    /// frame's CCMP header names its key.
    pub fn group_key(&mut self, key_id: GroupKeyId) -> GroupKeyPlace<'_, 'id, station!()> {
        let engine = &mut *self.engine;
        let installed = |group: &GroupPlace<'id, StationRole, GroupKey>| {
            group.live().is_some_and(|key| key.key_id == key_id)
        };
        if engine.places.groups.iter().any(installed) {
            return GroupKeyPlace::Installed(InstalledGroupKey { engine, key_id });
        }
        let empty = engine
            .places
            .groups
            .iter_mut()
            .find_map(|group| match group.now() {
                GroupNow::Empty(slot) => Some(slot),
                GroupNow::Installed(_) => None,
            });
        match empty {
            Some(slot) => GroupKeyPlace::Empty(EmptyGroupKey { slot, key_id }),
            None => GroupKeyPlace::Full,
        }
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> EmptyKey<'a, engine!(), PEERS>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Install `key` as the link's: the peer's data waits, and once no chain
    /// of it is on the air the key is written; then what the port holds
    /// unpublished of the peer is withdrawn and the key is the link's
    /// ([`Told::key_ended`]).
    ///
    /// Its frames are counted from the first: the port says of a frame of another
    /// installation that it is of an earlier key.
    pub fn install<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        key: NewKey,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        // Written at once when the peer's air is quiet.
        peer.slot(&mut engine.places.keys).next(Some(key));
        let places = engine.advance_places(turn);
        earliest(places, engine.intake(turn))
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> InstalledKey<'a, engine!(), PEERS>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Remove the link's key: the peer's data waits, its frames are refused
    /// from now on, its receive agreements end, what they retained goes back
    /// undelivered, and once no chain of the peer is on the air the key is
    /// removed; then what the port holds unpublished of it, and what is being written, is
    /// lost, and the
    /// place is empty
    /// ([`Told::key_ended`] with [`KeyWritten::Removed`]). Protected data finds
    /// no key from then on and is refused, sent or received, also a frame that came
    /// under this one and is read later.
    pub fn remove<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        // What the agreements retain was received under the key.
        self.engine.end_agreements(self.peer, turn);
        self.leaves(None, turn)
    }

    /// Put `key` in the place of the link's, which goes on: its receive
    /// agreements stay, and what waits in the port to be sent goes under `key`,
    /// each frame with a new packet number and its old Sequence Number.
    ///
    /// First what came under the old key is taken under its numbers: the ring
    /// is read, the holes of the peer's agreements are given up, and what waited
    /// behind them goes to the network in its order. From then on the old key's
    /// frames are refused, the peer's data waits, and once no chain of the peer
    /// is on the air the old key is removed and `key` installed right after it,
    /// told as one ([`Told::key_ended`] with [`KeyWritten::Installed`]). A frame of
    /// the old key that is read after that, one that ran at the write among them, is
    /// refused as an earlier key's: counted
    /// under the new one its high packet number would bar the new key's frames.
    ///
    /// Longest run: that of the ring's reading.
    pub fn renew<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        key: NewKey,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        // No unit is judged by the numbers of a key it did not come under: all
        // that came under this one is judged now.
        let read = engine.read_out(turn);
        engine.give_up_holes(peer, turn);
        let left = Self { engine, peer }.leaves(Some(key), turn);
        earliest(read, left)
    }

    /// The installed key leaves, for `next` when there is one.
    fn leaves<
        N: Network<P::Room, P::Lent, PEERS, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        next: Option<NewKey>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, peer } = self;
        peer.slot(&mut engine.places.keys).next(next);
        // What the fragments' contexts hold was received under the key.
        engine.forget_fragments(peer);
        let received = match engine.write_waiting(turn) {
            Some(rest) => rest,
            None => engine.receive_flowing(turn),
        };
        let places = engine.advance_places(turn);
        earliest(earliest(received, places), engine.intake(turn))
    }
}

/// What is asked of an access point's client.
impl<
    'a,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = AccessPointLayout<PEERS, GROUPS, AGREEMENTS>>,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> LinkedPeer<'a, access_point!(), PEERS>
{
    /// When a frame of the client last came, or else when its link was made.
    /// `None` never for a linked peer's handle, which borrows the engine.
    pub fn last_heard(&self) -> Option<Instant> {
        let linked = self.engine.places.plane.linked(self.peer)?;
        Some(linked.kept.heard)
    }
}

impl<'id> EmptyGroupKey<'_, 'id> {
    /// Install `key` through `port` at once: group frames of its ID are
    /// taken from now on, each packet number above `received`, the highest
    /// the access point says it used (the Key RSC of the message that
    /// carried the key: IEEE Std 802.11-2020, 12.7.2).
    ///
    /// The slot was empty and no key of the ID was installed. A frame of a removed
    /// one that is read later is told by the port as an earlier key's.
    pub fn install<P: ControlCommands<'id>>(
        self,
        key: &Ccmp128Key,
        received: CcmpPacketNumber,
        port: &mut P,
    ) {
        let Self { slot, key_id } = self;
        let live = GroupKey {
            key_id,
            receive: CcmpRxReplayState::new(received),
        };
        slot.install(port, key_id, key, live);
    }
}

impl<
    'a,
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> InstalledGroupKey<'a, station!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Remove the key at once: another key of its ID may be installed. Its group
    /// frames still in the ring, or on the air, are refused as they are read.
    pub fn remove<
        N: Network<P::Room, P::Lent, 1, MSDU>,
        R: Rates<'id, P::Caps>,
        E: EventSink<DataEvent>,
        C: Told<'id>,
        D: BackoffSource,
    >(
        self,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rest {
        let Self { engine, key_id } = self;
        for group in &mut engine.places.groups {
            if group.live().is_some_and(|key| key.key_id == key_id)
                && let GroupNow::Installed(live) = group.now()
            {
                live.remove(turn.port, |_key| {});
            }
        }
        engine.receive_flowing(turn)
    }
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> engine!()
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = EngineLayout<I, PEERS, GROUPS, AGREEMENTS>>,
{
    /// The engine of stopped data, written into `slot` and built once of its
    /// interface's `rights` and the installation's `gate`, which it holds for
    /// the installation's life: the plane, the peers' pairwise key places, the
    /// group slots, the receive agreements and the rule. It takes at most
    /// `budget` grants a section (at least one), its receive half under
    /// `policy`, the composition's.
    ///
    /// Its chains contend, and its MSDUs live, by the set of `bss`: an access
    /// point's own, a station's until it joins one ([`BssData::unknown`]).
    pub fn place<'s, const CONTEXTS: usize>(
        slot: &'s mut MaybeUninit<Self>,
        budget: u8,
        policy: ReceivePolicy,
        bss: BssData<P::Caps>,
        rights: InterfaceRights<'id, I, PEERS, GROUPS, AGREEMENTS>,
        gate: TransmitGate<'id>,
        fragments: &'id mut [FragmentContext; CONTEXTS],
    ) -> &'s mut Self {
        let InterfaceRights {
            pairwise,
            groups,
            agreements,
            receive: rule,
        } = rights;
        let places = Places::new(
            DataPlane::new(bss),
            pairwise,
            groups,
            RxBlockAckStorage::new(agreements, policy.gap, policy.agreements),
            rule,
            gate,
            Receive::new(policy.late, Fragments::new(fragments, policy.reassembly)),
        );
        slot.write(Self {
            budget: if budget == 0 { 1 } else { budget },
            ring: policy.ring,
            places,
            data: Data::Rested,
            queues: TxQueues::new(),
            _fits: Self::GEOMETRY,
        })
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
    WmmUserPriority::ALL
        .into_iter()
        .all(|tid| port.queue(QueueId::new(peer, tid)).out.get() == 0)
}

/// No buffer is free: of the peers that are held the one held longest
/// gives one, its oldest frame of the lowest access category it has laid.
/// The frame is lost, as told; whether one was taken.
///
/// A held peer's frames stay in the port, since their memory went home
/// as they were laid: without this, enough sleepers would leave no buffer
/// to anyone.
///
/// SOURCE: IEEE Std 802.11-2020, 11.2.3.6, k) (an access point may
/// delete what it buffers when buffers are short). The bound of
/// 11.2.3.10, the station's Listen Interval, is of a deletion for age;
/// the time here only orders the clients.
fn give_up_held<
    'id,
    P,
    K: Ieee80211Capabilities,
    L,
    E: EventSink<DataEvent>,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    port: &mut P,
    plane: &DataPlane<K, L, Kept, PEERS>,
    events: &mut E,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let laid = |peer: Peer<PEERS>| {
        WmmUserPriority::ALL
            .into_iter()
            .map(move |tid| QueueId::new(peer, tid))
            .filter(|queue| port.queue(*queue).waiting().get() != 0)
            .min_by_key(|queue| rank(queue.tid()))
    };
    let longest = Peer::<PEERS>::every()
        .filter_map(|peer| match plane.linked(peer)?.kept.carriage {
            Carriage::Held { since } => Some((since, laid(peer)?)),
            Carriage::Carrying => None,
        })
        .min_by_key(|(since, _)| *since);
    let Some((_, queue)) = longest else {
        return false;
    };
    let taken = port.withdraw(queue).is_some();
    if taken {
        report(events, || DataEvent::DataLost(DataLoss::HeldTooLong));
    }
    taken
}

/// The lanes of `receive` that took a number, for the search's key: the
/// rest are as they began.
#[cfg(test)]
fn taken_lanes(receive: &CcmpRxReplayState) -> std::string::String {
    (0..16)
        .filter_map(Tid::new)
        .map(CcmpReplayLane::Tid)
        .chain([CcmpReplayLane::NonQos])
        .map(|lane| (lane, receive.highest(lane)))
        .filter(|(_, highest)| *highest != CcmpPacketNumber::ZERO)
        .map(|(lane, highest)| std::format!(" {lane:?}:{}", highest.value()))
        .collect()
}

#[cfg(test)]
impl Kept {
    /// What is kept of one of `PEERS` peers, named.
    fn key<const PEERS: usize>(&self) -> std::string::String {
        std::format!(
            "{:?} {:?} {:?} {:?}",
            // A station is told of no client's state.
            (PEERS > 1).then_some((self.heard, self.told)),
            // Of one peer no other is held before it.
            (self.carriage.is(), (PEERS > 1).then_some(self.carriage)),
            self.hold,
            // A filter that accepted nothing is as any other.
            (self.accepted != RxDuplicateFilter::new()).then_some(self.accepted)
        )
    }
}

#[cfg(test)]
impl GroupKey {
    fn key(&self) -> std::string::String {
        std::format!("{:?}{}", self.key_id, taken_lanes(&self.receive))
    }
}

#[cfg(test)]
impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const WINDOW: usize,
> engine!()
where
    P::Link<I>: core::fmt::Debug,
{
    /// The engine's whole state, read from its private fields, for the
    /// search that merges equal states.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a `String` takes every write"
    )]
    pub(crate) fn key(&self) -> std::string::String {
        use core::fmt::Write;
        let running =
            |name: &str, running: &Places<'id, I, P, PEERS, GROUPS, AGREEMENTS, WINDOW>| {
                std::format!(
                    "{name}|{}|{:?} {:?} {:?}|{}",
                    running.receive.key(running.agreements.deadline()),
                    running.gate.is(),
                    running
                        .keys
                        .iter()
                        .map(PeerKey::describe)
                        .collect::<std::vec::Vec<_>>(),
                    running
                        .groups
                        .iter()
                        .map(|group| group.live().map(GroupKey::key))
                        .collect::<std::vec::Vec<_>>(),
                    running.plane.key(Kept::key::<PEERS>)
                )
            };
        let mut key = std::format!(
            "{}|{}|",
            self.budget,
            running(
                match self.data {
                    Data::Stopped => "stopped",
                    Data::Rested => "rested",
                    Data::Flowing(_) => "flowing",
                },
                &self.places
            )
        );
        let _ = write!(key, "{}", self.queues.key());
        key
    }
}

mod keys;
mod receive;
mod senders;
pub use keys::NewKey;
use keys::{Asked, KeyAir, KeyIs, PeerKey};
pub use receive::{AMSDU_MSDUS, CopyPermit, EthernetSpan, LendPermit, Room, RxRefusal, RxRefusals};
use receive::{Flow, Links, Receive, Ring, Rounded};
use senders::Senders;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::MSDU;
