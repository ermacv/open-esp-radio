//! The engine's transmit half (`design/engine-contract-2026-11-15.md`,
//! B3e, under `design/port-contract-2026-11-16.md` where the two differ):
//! one sans-IO core an installation, between the port, the network's
//! transport and the interfaces' controllers.
//!
//! **The radio and its parts.** What the interfaces share is the radio's, once: the queues of
//! all peers and the accounts of the air, the gate, the receive round with what waits for the
//! network, the turn's budget and the buffers that are out. An interface is a part
//! ([`Part`]): its data's state, its peers and links, its keys, groups, agreements and rule.
//! The radio's sections ask the parts by one list of questions, and nothing else crosses; a
//! view reaches its part itself. An engine has one interface ([`EngineOfStation`],
//! [`EngineOfAccessPoint`]), or a station's and
//! an access point's ([`EngineOfBoth`]).
//!
//! **A state is a sum.** The engine is made where it stays, once, of
//! its interfaces' rights ([`EngineOfStation::place`], [`EngineOfBoth::place`]): each of its tables,
//! each part and the engine itself has a place in one room ([`RoomOf`]), which lies on a static's
//! octets for the installation's time. It holds every place of the
//! contract for the installation's life: the data plane, the
//! gate's, the keys', the groups', the receive agreements' and the rule's
//! places. The data rests, flows or is stopped; a peer's entry is free, or linked with its link. Where a large value is built into a
//! variant (a link at an association), the copy is marked at its site for
//! the audit of copies and frames.
//!
//! The data flows or not for the whole engine, as the radio runs: an interface beside another
//! has no such state, and begins and ends by its controller's commands. The stop of the data
//! answers at once: the intake closes, every link ends, and what the port holds of an ended link
//! on a free hardware queue is withdrawn. A chain still on the air settles as it ends, or as the radio's stop
//! ends it; at the radio's stop the places rest in place
//! ([`StoppedData::rest`]), each chain the stop ended settled, its frames
//! lost with their fate unknown, and every frame left withdrawn.
//!
//! A controller lent the engine in its step reads a **view of a place** and
//! acts on its variant: a transition is a method of the variant's handle,
//! so it exists only where it may happen, and nothing outlives the step:
//!
//! - [`EngineData`], of the engine: [`RestedData::flows`]; [`FlowingEngine::interface`],
//!   [`FlowingEngine::stop`]; [`StoppedData::rest`];
//! - [`FlowingData`], of an interface ([`Engine::interface`]): [`FlowingData::access_point`] of a
//!   station and [`FlowingData::client`] of an access point, [`FlowingData::gate`];
//! - [`PeerPlace`]: `FreePeer::link`; [`LinkedPeer::unlink`],
//!   [`LinkedPeer::hold`], [`LinkedPeer::release`], an access point's client's
//!   `LinkedPeer::polled`,
//!   [`LinkedPeer::naming`],
//!   [`LinkedPeer::tx_agreement_ended`];
//! - [`NamePlace`]: [`UnnamedTids::name`]; [`DrainingTid::release`];
//!   [`NamedTid::release`],
//!   [`NamedTid::tx_agreement`]: a TID's agreement begins only on its named
//!   number;
//! - the gate's, the contract's own ([`GateNow`]), lent with the port
//!   inside [`FlowingData::gate`], which makes the intake's pass after it;
//!   its closing ends in the port;
//! - [`EngineGate`], the engine's behind its gate: [`OpenEngine::leaves`], [`ShutEngine::arrives`];
//! - [`KeyPlace`]: [`EmptyKey::install`], [`InstalledKey::renew`],
//!   [`InstalledKey::remove`]: a key goes into an empty place alone;
//!   A key, a receive agreement and the receive rule are written through the port at once, in the
//!   engine's step; a peer's key only while no chain of that peer
//!   is on the air, which the engine waits for itself: the peer's data
//!   stands until the write ([`LinkedPeer::key`]).
//!
//! The pump calls the sections, functions of what woke it, each lent the
//! port, the network's end, the events' sink and the
//! controller's end ([`Turn`]): [`Engine::offered`] (the intake: answers, raises,
//! grants, publish, again while it moved something, within one budget; a
//! budget that ran out with more to grant owes a round), [`Engine::round`]
//! and [`Engine::transmitted`] (each chain's end, pulled, its settlement,
//! the gate's closing and the key that waits, the intake). Each answers whether a round is owed
//! ([`Rest`]); by the clock the engine wants [`Engine::due`] at [`Engine::deadline`].
//!
//! Data is sent by one code whoever it is for ([`DataPlane`]): a station's
//! to its access point, an access point's to its clients, aggregated under
//! each peer's transmit agreements. Each MSDU is written by the network in a buffer the
//! engine lends it ([`crate::network`]) and laid in the port's
//! book ([`EnginePort`]), and each
//! publication is named from the records the port shows. The roles differ in
//! whom an MSDU goes to and whose frames are heard ([`InterfaceRole::ROLE`]),
//! and in nothing else: each peer has its link, its key and its agreements.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroUsize;
use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;

use oer_portable_records_contracts_events::{EventSink, report};
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint as AccessPointRole, BackoffSource, ChainLength, ClosingGate, ControlCommands,
    DataPlanePort, FrontLength, GateIs, GateNow, GroupPlace, GroupSlot, HardwareIs,
    Ieee80211Capabilities, InterfaceLayout, InterfaceProtection, InterfaceRights, InterfaceRole,
    KeyStays, KeyWritten, MpduOctets, NoBuffer, OpenGate, PLACES, RadioLayout,
    Receives as ReceivesOf, RingUnits, RuleNow, RuleOff, RulePlace, RuleSet, Running, ShutGate,
    Station as StationRole, StationReceive, Stopped, TransmitGate, TxContender, UnitHandle,
    VifRole,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    AgreementAsk, BankShare, OwedDelba, RX_BLOCK_ACK_WINDOW, RxBlockAckRoom, RxBlockAckStorage,
    RxBlockAckTypes,
};
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpRxReplayState;
use oer_protocols_ieee80211_core_upper_mac::duplicate::RxDuplicateFilter;
pub use oer_protocols_ieee80211_core_upper_mac::fragmentation::FragmentContext;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::Fragments;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::management_protection::SaQueryTransaction;
use oer_protocols_ieee80211_wire::multiple_bssid::NamedBss;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
#[cfg(test)]
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmAccessCategory, WmmUserPriority};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;

use crate::engine::part::{Completed, NextIs};
use crate::events::NextChain;
use crate::events::{DataEvent, DataLoss};
use crate::heard::{Heard, Stranger, Units};
use crate::names;
pub use crate::names::{Client, Member, PeerOf, Whose};
use crate::network::{GrantWay, Holds, Partial, Said, TakesGrant as _};
use crate::numbers::{Hold, LinkNumbers};
use crate::own::{Commanding, Fate, own_blocks};
pub use crate::plane::NewLink;
use crate::plane::{
    BssData, ClientLink, DataPlane, Form, LinkRates, Linked, NotRenumbered, NotTaken, Publishing,
    TxWindow, Withdrawn, rest_chains, withdraw_queue,
};
use crate::queues::{CONTENDERS, QueueId, QueueSet, TxList, TxQueues, precedence};
use crate::record::{Attempt, Settled, What, engaged, publish_chosen};
pub use crate::record::{EnginePort, EngineTx, Frame};
use oer_protocols_ieee80211_core_upper_mac::peers::PeerSet;

pub use crate::network::{
    Answer, BelowTheLevel, Grant, More, Network, OnItsOwnHart, Receives, Sends, Stands,
};

/// What the engine tells the interface's controller in a section, handed
/// over at once: the pump's end of the controller.
pub trait Told<'id, L, M, const PEERS: usize> {
    /// The tickets of the units that it is lent.
    type Units: Units;

    /// Its tickets: the engine asks for one a frame.
    fn units(&self) -> &Self::Units;
    /// The same, to take one.
    fn units_mut(&mut self) -> &mut Self::Units;

    /// A received management frame or EAPOL, lent with its ticket. A protected one of a peer was
    /// verified by the port, and its packet number is above every one before it; an open one of a
    /// peer whose link protects its management frames proves nothing ([`Heard::class`]). The Block
    /// Ack Actions of a receive agreement are the engine's, which answers them.
    ///
    /// There is a place for each: as many are on their way as there are tickets.
    fn heard(&mut self, unit: Heard<L, M, <Self::Units as Units>::Ticket, PEERS>);

    /// Data or a PS-Poll came to an access point from an address that has no link, before the frame that
    /// says it goes its own way. A station's engine tells none. The word has a ticket as a frame of a
    /// stranger's has, one an address: without one it is dropped, and counted.
    fn stranger(&mut self, stranger: Stranger<<Self::Units as Units>::Ticket>);
}

/// Whose a frame for a controller is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameOf<const PEERS: usize> {
    /// A linked peer's, to the interface it is linked to.
    Peer(Peer<PEERS>),
    /// Of a station that has no link: to an interface of ours, to a group, or what a station
    /// overhears.
    Stranger(Readers),
}

/// The interfaces that a frame of a stranger is for: their controllers stand on one level, and read
/// one unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readers {
    /// That of this role.
    One(VifRole),
    /// Both.
    Both,
}

/// Who stands about the engine beside the port: the network's end, the events'
/// sink, the controller's end and the source of the backoff draws. The four go together
/// everywhere, so they are one parameter.
pub trait Surrounding {
    type Network;
    type Events;
    type Told;
    type Draws;
}

impl<N, E, C, D> Surrounding for (N, E, C, D) {
    type Network = N;
    type Events = E;
    type Told = C;
    type Draws = D;
}

/// A [`Surrounding`] of an engine of `PEERS` peers on the port `P`, whose frames have at most
/// `MSDU` octets: what each of the four does.
pub trait Surrounds<'id, P: DataPlanePort<'id>, const PEERS: usize, const MSDU: usize>:
    Surrounding<
        Network: Network<P::Room, P::Lent, PEERS, MSDU>,
        Events: EventSink<DataEvent>,
        Told: Told<'id, P::Lent, P::Meta, PEERS>,
        Draws: BackoffSource,
    >
{
}

impl<'id, P: DataPlanePort<'id>, X, const PEERS: usize, const MSDU: usize>
    Surrounds<'id, P, PEERS, MSDU> for X
where
    X: Surrounding<
            Network: Network<P::Room, P::Lent, PEERS, MSDU>,
            Events: EventSink<DataEvent>,
            Told: Told<'id, P::Lent, P::Meta, PEERS>,
            Draws: BackoffSource,
        >,
{
}

/// What one section is lent: the port, those about the engine and the section's one instant.
pub struct Turn<'t, P, X: Surrounding> {
    pub port: &'t mut P,
    pub network: &'t mut X::Network,
    pub events: &'t mut X::Events,
    pub told: &'t mut X::Told,
    /// The source each chain's start draws its backoff of
    /// ([`BackoffSource`]).
    pub draws: &'t mut X::Draws,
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

    /// Its index in a table of the peers.
    pub const fn index(self) -> Index<PEERS> {
        self.0
    }

    /// The peer at a table's `index`.
    pub(crate) const fn of_index(index: Index<PEERS>) -> Self {
        Self(index)
    }

    /// Every peer, in their order. No pass goes over them: it asks those that have a link.
    pub fn every() -> impl Iterator<Item = Self> {
        Index::every().map(|peer| {
            crate::names::whole_table();
            Self(peer)
        })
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

/// The layout of an installation of both interfaces: what an engine of both runs on.
pub type BothLayout<
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
> = RadioLayout<(
    InterfaceLayout<StationRole, 1, STATION_GROUPS, STATION_AGREEMENTS>,
    InterfaceLayout<AccessPointRole, CLIENTS, GROUPS, AGREEMENTS>,
)>;

/// The layout of a station alone.
pub type StationLayout<const GROUPS: usize, const AGREEMENTS: usize> =
    EngineLayout<StationRole, 1, GROUPS, AGREEMENTS>;

/// The layout of an access point of `PEERS` clients alone.
pub type AccessPointLayout<const PEERS: usize, const GROUPS: usize, const AGREEMENTS: usize> =
    EngineLayout<AccessPointRole, PEERS, GROUPS, AGREEMENTS>;

/// A station's link to its access point, as its controller makes it, with
/// what the BSS it joined goes by.
pub struct StationLink<K> {
    pub bss: BssData<K>,
    pub link: NewLink,
    pub rates: LinkRates,
}

/// Whether a client listens, as the last exchange that it began says (IEEE Std 802.11-2024,
/// 11.2.3.2). It is written where the frame is heard, so nothing goes to a client after the
/// frame that says it sleeps, and it is kept nowhere else: who needs it asks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sleep {
    /// It listens, as a client does from its association on. A station's access point always
    /// does.
    Awake,
    Asleep {
        since: Instant,
        poll: Retrieval,
        letter: Letter,
    },
}

/// What of a management frame of its controller's for a client that sleeps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Letter {
    Nothing,
    /// One waits for it, unlaid.
    Waits,
    /// It asked to be taken in since it slept, and so it listens for the answer: one that is given goes. Its data does
    /// not, for anybody can ask that in its name.
    Goes,
}

/// What a client that sleeps asked for by a PS-Poll: one MSDU a poll, and until that one was
/// delivered or given up another poll asks for nothing (IEEE Std 802.11-2024, 11.2.3.6, h)).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retrieval {
    /// Nothing: no poll is open.
    Nothing,
    /// One MSDU, of the highest access category that has one. None went yet.
    Owed,
    /// Nothing waits for the client: it is told so by a Null, which is not on the air yet.
    Empty,
    /// The MSDU went, of this TID: it is on the air, or missed and goes again.
    Sent(WmmUserPriority),
    /// A reply of a receive agreement went for it, or our SA Query Request, each of which is a
    /// frame to buffer as an MSDU is (IEEE Std 802.11-2024, 11.2.2), or the Null: it is on the air,
    /// or missed and goes again.
    Reply,
}

/// What of a peer's data goes now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Goes {
    Nothing,
    All,
    /// The next frame of the highest access category that has one: a sleeper's poll.
    Next,
    /// The head of this TID's list again, which answered a poll and missed.
    Again(WmmUserPriority),
    /// Nothing: a reply that the interface owes the client answers its poll, or a Null.
    Reply,
    /// Nothing, of a group that a sleeper holds: one frame is laid ahead for the next DTIM beacon.
    Ahead,
    /// Before any frame of the access point's clients, and of its own category before any frame,
    /// one at a time: the group's, behind a DTIM beacon.
    First,
}

/// What the engine keeps of an installed group key, in the key's place.
pub struct GroupKey {
    /// The key ID its frames name.
    key_id: GroupKeyId,
    /// The highest packet number taken as received, a lane a TID.
    receive: CcmpRxReplayState,
    /// How many keys were installed behind it: the oldest has the most.
    newer: u8,
}

/// The owners the receive agreements hold: the port's slots and running
/// agreements, and the handles of the units the reorder retains.
pub struct EngineAgreements<'id, I, K, H>(PhantomData<(Brand<'id>, Of<I>, K, Of<H>)>);

/// The interface a type is of.
type Of<I> = fn() -> I;

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = fn(&'id ()) -> &'id ();

impl<'id, I: InterfaceRole, K: Ieee80211Capabilities, H> RxBlockAckTypes
    for EngineAgreements<'id, I, K, H>
{
    type Frame = UnitHandle<'id, H>;
    type Caps = K;
}

/// The receive agreements of the data: `AGREEMENTS` banks, each the port's
/// slot's place, for the agreements of `PEERS` peers, and a cell for each
/// of the port's staging places, since every unit the reorder retains is in one.
type Agreements<
    'r,
    'id,
    I,
    K,
    H,
    const PEERS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> = RxBlockAckStorage<
    'r,
    'id,
    I,
    EngineAgreements<'id, I, K, H>,
    PEERS,
    AGREEMENTS,
    STAGING,
    WINDOW,
>;

/// The places of their tables.
type AgreementsRoom<
    'id,
    I,
    K,
    H,
    const PEERS: usize,
    const AGREEMENTS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> = RxBlockAckRoom<'id, I, EngineAgreements<'id, I, K, H>, PEERS, AGREEMENTS, STAGING, WINDOW>;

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
    Held { since: Instant, waits: HeldFor },
}

/// What a held link waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HeldFor {
    /// Its controller's word.
    Word,
    /// The same, behind a message of a handshake after which the peer's data comes at once: the last
    /// EAPOL of it came for its controller then.
    Came(Instant),
    /// That the peer has our message, the station's Message 4. The access point sends under the key once
    /// it verified it (IEEE Std 802.11-2024, 12.7.6.5), so a frame that the key verifies says that it has
    /// it.
    Went,
    /// That the station, which carried, is back on its channel. Its own data rests from its word that it leaves on; what the
    /// controller gives and what the engine says of the station's sleep goes. What comes is taken: the access point sends
    /// until it has heard that the station sleeps, and the MAC has acknowledged that, so nobody sends it again.
    Leaves,
    /// The end of a silence around a move of the network: nothing of the station's goes on the BSS's
    /// channel, its data as little as its controller's frames and the engine's own. What comes is taken
    /// as it was before. Behind it the link is as it says.
    Silence(Silence, Behind),
}

/// Until when a station is silent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Silence {
    /// The controller's word, or the port's move for good.
    Rests,
    /// The port moved for good, and nobody heard the access point there: a frame of it from the new
    /// channel, or the controller's word.
    Unheard,
}

/// What a link is behind a silence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Behind {
    Carries,
    /// Held for the controller's word.
    Held,
    /// Held as [`HeldFor::Went`].
    Went,
    /// Held as [`HeldFor::Leaves`].
    Leaves,
}

impl Carriage {
    const fn new(carrying: Carrying, now: Instant) -> Self {
        match carrying {
            Carrying::Carrying => Self::Carrying,
            Carrying::Held => Self::held(now),
        }
    }

    /// Whether what the peer sends is taken, as [`Self::Carrying`] says of our own data too.
    const fn is(self) -> Carrying {
        match self {
            Self::Carrying
            | Self::Held {
                waits: HeldFor::Leaves | HeldFor::Silence(_, Behind::Carries | Behind::Leaves),
                ..
            } => Carrying::Carrying,
            Self::Held { .. } => Carrying::Held,
        }
    }

    /// Whether nothing of the interface may go on its channel.
    const fn is_silent(self) -> bool {
        matches!(
            self,
            Self::Held {
                waits: HeldFor::Silence(..),
                ..
            }
        )
    }

    /// Hold it from `now` on, or as long as it is held already. No answer to our message opens it any
    /// more.
    const fn hold(&mut self, now: Instant) {
        match self {
            Self::Carrying => *self = Self::held(now),
            Self::Held { waits, .. } => match waits {
                HeldFor::Went | HeldFor::Leaves => *waits = HeldFor::Word,
                HeldFor::Silence(_, behind) => *behind = Behind::Held,
                HeldFor::Word | HeldFor::Came(_) => {}
            },
        }
    }

    /// The station leaves its channel for a while from `now` on ([`HeldFor::Leaves`]). A link that was held stays so, and
    /// goes on refusing.
    const fn leaves(&mut self, now: Instant) {
        match self {
            Self::Carrying => {
                *self = Self::Held {
                    since: now,
                    waits: HeldFor::Leaves,
                }
            }
            Self::Held {
                waits: HeldFor::Silence(_, behind @ Behind::Carries),
                ..
            } => *behind = Behind::Leaves,
            Self::Held {
                waits: HeldFor::Leaves | HeldFor::Silence(_, Behind::Leaves),
                ..
            } => {}
            Self::Held { .. } => self.hold(now),
        }
    }

    /// Our message goes behind which the link's data does. One that carried before the station left is let go by its
    /// return alone.
    const fn message_goes(&mut self) {
        if let Self::Held { waits, .. } = self {
            match waits {
                HeldFor::Leaves | HeldFor::Silence(_, Behind::Leaves) => {}
                HeldFor::Silence(_, behind) => *behind = Behind::Went,
                HeldFor::Word | HeldFor::Came(_) | HeldFor::Went => *waits = HeldFor::Went,
            }
        }
    }

    const fn held(since: Instant) -> Self {
        Self::Held {
            since,
            waits: HeldFor::Word,
        }
    }

    /// EAPOL of the peer came at `now`.
    const fn eapol_came(&mut self, now: Instant) {
        if let Self::Held {
            waits: waits @ (HeldFor::Word | HeldFor::Came(_)),
            ..
        } = self
        {
            *waits = HeldFor::Came(now);
        }
    }

    /// The interface is silent from `now` on, until `silence` ends.
    const fn is_silenced(&mut self, silence: Silence, now: Instant) {
        let (since, behind) = match *self {
            Self::Carrying => (now, Behind::Carries),
            Self::Held { since, waits } => (
                since,
                match waits {
                    HeldFor::Word | HeldFor::Came(_) => Behind::Held,
                    HeldFor::Went => Behind::Went,
                    HeldFor::Leaves => Behind::Leaves,
                    HeldFor::Silence(_, behind) => behind,
                },
            ),
        };
        *self = Self::Held {
            since,
            waits: HeldFor::Silence(silence, behind),
        };
    }

    /// What a silence of the kind `of` waited for came: whether there was one.
    const fn is_over(&mut self, of: Silence) -> bool {
        let (since, behind) = match (*self, of) {
            (
                Self::Held {
                    since,
                    waits: HeldFor::Silence(Silence::Rests, behind),
                },
                Silence::Rests,
            )
            | (
                Self::Held {
                    since,
                    waits: HeldFor::Silence(Silence::Unheard, behind),
                },
                Silence::Unheard,
            ) => (since, behind),
            (Self::Carrying | Self::Held { .. }, _) => return false,
        };
        *self = match behind {
            Behind::Carries => Self::Carrying,
            Behind::Held => Self::held(since),
            Behind::Went => Self::Held {
                since,
                waits: HeldFor::Went,
            },
            Behind::Leaves => Self::Held {
                since,
                waits: HeldFor::Leaves,
            },
        };
        true
    }
}

/// When a client was last heard ([`ClientReading`]); before its first frame, when its
/// link was made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LastHeard {
    /// By any frame in its name, which anybody can send.
    pub frame: Instant,
    /// By a frame that its pairwise key verified and whose packet number was new: the
    /// client holds its association. A frame that is played back says nothing.
    pub verified: Instant,
}

/// What the engine keeps of a linked peer beside its link.
struct Kept<Pace> {
    carriage: Carriage,
    /// The last frame accepted from the peer in each of its sequence
    /// spaces: a link's, so a new link remembers nothing of the last.
    accepted: RxDuplicateFilter,
    /// When a frame of it last came, or its link was made.
    heard: Instant,
    /// When one last came that its key verified and no counter refused, or its link was made.
    verified: Instant,
    sleep: Sleep,
    query: Query,
    watch: Watch,
    /// The rates of its data. The controller is the link's: a new one knows nothing of the last.
    rates: Pace,
    /// The slowest rate that both sides have.
    slowest: LegacyRate,
}

impl<Pace> Kept<Pace> {
    /// The peer's sleep, by which its data goes; `None` where nothing of it goes: its link is held, a write
    /// of its key, which `key` says of, waits for the air, or the radio's `air` is elsewhere.
    fn passes(&self, air: radio::Air, key: KeyIs) -> Option<Sleep> {
        let goes =
            air == radio::Air::Here && self.carriage == Carriage::Carrying && key != KeyIs::Writing;
        goes.then_some(self.sleep)
    }

    /// The poll of a peer that sleeps is `next`; of one that listens nothing changes.
    const fn poll_is(&mut self, next: Retrieval) {
        if let Sleep::Asleep { poll, .. } = &mut self.sleep {
            *poll = next;
        }
    }

    /// Whether a management frame of the controller's waits for the peer, which sleeps.
    const fn given_waits(&self) -> bool {
        matches!(
            self.sleep,
            Sleep::Asleep {
                letter: Letter::Waits,
                ..
            }
        )
    }

    /// The peer asks to be taken in: one that slept listens for the answer.
    fn asks_to_join(&mut self) {
        if let Sleep::Asleep { letter, .. } = &mut self.sleep {
            *letter = Letter::Goes;
        }
    }

    /// The peer, which slept, says so again: it listens for no answer any more.
    fn sleeps_on(&mut self) {
        if let Sleep::Asleep {
            letter: letter @ Letter::Goes,
            ..
        } = &mut self.sleep
        {
            *letter = Letter::Nothing;
        }
    }

    /// The MSDU of `tid` left: a poll that it answered is over.
    fn answered(&mut self, tid: WmmUserPriority) {
        if let Sleep::Asleep { poll, .. } = &mut self.sleep
            && *poll == Retrieval::Sent(tid)
        {
            *poll = Retrieval::Nothing;
        }
    }

    /// A chain of the peer was delivered. While its poll is owed an answer that chain is from before
    /// the client slept: it takes it for the answer, and dozes when no more was said to wait. So
    /// the poll is over: an MSDU that went now would go to nobody, through its whole plan. If the
    /// client had heard it before it polled, it polls again at the next beacon.
    fn answered_by_another(&mut self) {
        if let Sleep::Asleep { poll, .. } = &mut self.sleep
            && *poll == Retrieval::Owed
        {
            *poll = Retrieval::Nothing;
        }
    }

    /// A reply to the peer came to `fate`: the poll that it answered is over. One that was delivered
    /// from before the client slept answers a poll as a chain of data does
    /// ([`Self::answered_by_another`]).
    fn replied(&mut self, fate: Fate) {
        if let Sleep::Asleep { poll, .. } = &mut self.sleep
            && (matches!(*poll, Retrieval::Reply | Retrieval::Empty)
                || (*poll == Retrieval::Owed && fate == Fate::Answered))
        {
            *poll = Retrieval::Nothing;
        }
    }

    /// The question to the peer, which waited, was written.
    const fn question_written(&mut self) {
        if let Query::Waits(question, how) = self.query {
            self.query = Query::Written(question, how);
        }
    }

    /// The ADDBA Request of `tid` came to `fate`, while the peer's data goes by `sleep` ([`Self::passes`]). One
    /// that did not end before its peer fell asleep or its link rests waits again, and its TID's data
    /// goes until it may go itself, with another number.
    fn ask_ended(
        &mut self,
        numbers: &mut LinkNumbers,
        tid: WmmUserPriority,
        fate: Fate,
        sleep: Option<Sleep>,
    ) {
        let cut = matches!(fate, Fate::Unsent | Fate::CutShort);
        self.query = match self.query {
            Query::Written(question, how)
                if cut && sleep != Some(Sleep::Awake) && numbers.hold().tid() == Some(tid) =>
            {
                numbers.unhold();
                Query::Waits(question, how)
            }
            _ => Query::Ended(fate),
        };
    }
}

/// Where the watch of a peer's TIDs stands, by which its controller learns that one wants an agreement
/// or that one is idle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Watch {
    /// Its controller watches nothing.
    Nothing,
    /// It watches the TIDs `of`. No agreement of theirs was idle for too long before `idle`; a BlockAck
    /// moves that on, and it is read again as it comes.
    Out {
        of: Priorities,
        idle: Option<Instant>,
    },
    /// This is so, and its controller has not read it.
    Says(Watched),
}

/// What a controller has a peer asked or told by a frame that the engine writes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Question {
    /// Whether a client holds its association (IEEE Std 802.11-2024, 11.13): an SA Query Request. It is
    /// kept for one that sleeps as a reply of a receive agreement is: the beacon says so, and a poll or
    /// the waking brings it (11.2.2).
    Association(SaQueryTransaction),
    /// An agreement for what is sent to it: an ADDBA Request, which serves nobody that sleeps and waits
    /// for its waking. The TID is sent nothing from the moment on at which the Request may go, until
    /// it is told what the TID has.
    Agreement(AgreementAsk),
    /// The end of one: a DELBA. It is kept as the first is.
    Ends(OwedDelba),
}

/// Where the question to a peer stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Query {
    Nothing,
    /// It is to be written, and goes so.
    Waits(Question, SaysHow),
    /// It was written, and lies in the port.
    Written(Question, SaysHow),
    /// It came to this, and its controller has not read it.
    Ended(Fate),
}

/// What a section leaves to do. When the engine wants a call though nothing came
/// it says itself ([`Engine::deadline`]), at any time: no section's answer holds an instant
/// that a later one could lose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a round that is owed is the pump's to make"]
pub enum Rest {
    /// Nothing until something comes: a fact of the port, the network, a command, or the
    /// engine's deadline. What a receive round left in the ring is such a fact: the port's
    /// receive fact stands for it.
    Event,
    /// The intake owes a round ([`Engine::round`]), in the pump's next pass: it has more to
    /// grant than its budget, a client woke, or a receive agreement owes its peer a reply.
    Round,
}

impl Rest {
    /// What two sections leave: a round when either does.
    pub const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Event, Self::Event) => Self::Event,
            (Self::Round, _) | (_, Self::Round) => Self::Round,
        }
    }
}

/// What is wrong with an engine over `staging` places with the receive
/// window `window` under a capability of `max_window`, if anything: a port
/// stages into at most the contract's places; the engine's tables of units have `rows` rows, one
/// a place; the window is 1 to the
/// capability; the reorder's frames (the window) leave a staging place free.
///
/// Of its `lent` buffers out at once and its port's `frames`: one at least, and no more than
/// there are beside the engine's own. Each of them has `bytes` octets, and holds the `longest` MPDU
/// of the capabilities: a role compares its own longest frame with that. Of the port's `subframes` one at least: a publication takes a
/// frame.
const fn engine_refusal(
    (staging, rows): (usize, usize),
    window: usize,
    max_window: Option<oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow>,
    subframes: ChainLength,
    (lent, own): (usize, usize),
    (frames, bytes, longest): (usize, usize, MpduOctets),
) -> Option<&'static str> {
    if bytes < longest.get() {
        Some("a port's transmit buffer holds the longest MPDU that its capabilities name")
    } else if subframes.get() == 0 {
        Some("a port's A-MPDU has one subframe at least")
    } else if lent == 0 || lent.saturating_add(own) > frames {
        Some(
            "the buffers out at once are 1 to the port's FRAMES less one an interface, the engine's own",
        )
    } else if staging > PLACES {
        Some("a port stages into at most the contract's PLACES")
    } else if rows != staging {
        Some(
            "the engine has a row for each of the port's staging places: its STAGING is the port's",
        )
    } else if window == 0
        || match max_window {
            Some(most) => window > most.get() as usize,
            None => true,
        }
    {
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
    /// How long the first data of a client is kept for its link, from its last EAPOL on: its
    /// controller reads the message that lets it go on another level. Longer than that level's
    /// longest run.
    pub first: Duration,
    /// How long a receive agreement's reorder holds a hole open before it
    /// gives the missing frames up.
    pub gap: NonZeroDuration,
    /// How long an MSDU in fragments may take from its first to its last
    /// (dot11MaxReceiveLifetime, IEEE Std 802.11-2024, 10.5).
    pub reassembly: Duration,
}

/// An interface's policy values, the composition's.
pub struct InterfacePolicy<K, R> {
    /// What its chains contend, and its MSDUs live, by: an access
    /// point's own, a station's until it joins one ([`BssData::unknown`]).
    pub bss: BssData<K>,
    /// The length above which a PSDU to one device, an aggregate's too, goes behind an RTS and its
    /// CTS (dot11RTSThreshold), while the network names no threshold of time.
    pub rts: RtsThreshold,
    /// How many receive agreements one of its peers may have at once: its banks are
    /// all its peers'.
    pub agreements: BankShare,
    /// What the rate controller of each of its peers is made with ([`RateControl::Config`]).
    pub rates: R,
}

/// The policy of an interface whose peers' rates `Pace` controls.
pub type PolicyOf<K, Pace> = InterfacePolicy<K, <Pace as RateControl>::Config>;

/// The addresses and the policies of a radio of both interfaces: the station's, then the access
/// point's.
pub type BothPolicies<K, Pace> = (BothAddresses, PolicyOf<K, Pace>, PolicyOf<K, Pace>);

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
        Self(NonZeroUsize::from(ring.get()))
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

/// The engine of an installation: the radio, once, and its `parts`, an interface each
/// ([`Part`]), in a tuple. Of the radio are the queues of its `PEERS` peers with the accounts of
/// the air, the gate, what waits for the network and the buffers that are out, at most
/// `LENT` at once. It runs on a port of `FRAMES` transmit buffers of `BYTES` octets and of `STAGING`
/// places for received units, a row for each in its tables (the port's own constant, checked where
/// it is built), and
/// sends frames of at most `MSDU` octets behind their Ethernet header.
///
/// What it needs of a part it asks (`part::Parts`).
pub struct Engine<
    'r,
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> {
    /// How buffers are lent.
    lending: Lending,
    /// The installation's transmit gate, whose state lies here alone.
    gate: TransmitGate<'id>,
    /// The present stay of the radio on a channel.
    stay: Stay,
    /// What the data of every interface is.
    data: Data,
    /// The received units the engine holds for the network.
    receive: Receive<'r, 'id, P::Held, STAGING>,
    queues: Occupied<'r, TxQueues<PEERS>>,
    /// The interfaces, each with its places, built once.
    parts: S,
    /// The relations were checked: no engine is built without them.
    _fits: EngineFits,
    /// The port it runs on, lent to each section.
    port: PhantomData<fn(P)>,
}

/// The engine of an installation that is a station: `GROUPS` group key slots, `AGREEMENTS`
/// receive agreements and the receive window `WINDOW`. Its controller's commands come with tickets
/// `T`.
pub type EngineOfStation<
    'r,
    'id,
    P,
    Pace,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
    T = (),
> = Engine<
    'r,
    'id,
    P,
    StationParts<'r, 'id, P, Pace, GROUPS, AGREEMENTS, STAGING, WINDOW, T>,
    1,
    LENT,
    MSDU,
    BYTES,
    FRAMES,
    STAGING,
>;

/// The engine of an installation that is an access point of `CLIENTS` clients: of `PEERS`
/// peers, one more than the clients, the group. Its controller's commands come with tickets `T`.
pub type EngineOfAccessPoint<
    'r,
    'id,
    P,
    Pace,
    const PEERS: usize,
    const CLIENTS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
    T = (),
> = Engine<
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
>;

/// The engine of an installation that is a station and an access point of `CLIENTS` clients:
/// of `PEERS` peers, two more than the clients. Each has its group key slots and receive
/// agreements; the receive window is one.
pub type EngineOfBoth<
    'r,
    'id,
    P,
    Pace,
    const PEERS: usize,
    const CLIENTS: usize,
    const LENT: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
    T = (),
    A = (),
> = Engine<
    'r,
    'id,
    P,
    Both<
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
    >,
    PEERS,
    LENT,
    MSDU,
    BYTES,
    FRAMES,
    STAGING,
>;

/// Which of the frames that the engine or a controller wrote go in a pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnTurn {
    /// A beacon.
    Beacon,
    /// Those that did not miss since data of their category had its turn.
    First,
    /// The others too: the data of their category had it.
    Missed,
}

/// Whether a publication behind another one of the same section may find something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Again {
    /// It finds nothing until a frame is laid or written: this one went over each category until its
    /// hardware queue was busy or no head of it was left to go, and nobody's turn hangs on what it sent.
    ByAFrame,
    Anyway,
}

/// Whose data goes, as it was worked out in a turn of the intake ([`Engine::goers`]).
#[derive(Clone, Debug, Eq, PartialEq)]
struct Goers<const PEERS: usize> {
    /// The peers of whom every queue goes.
    all: PeerSet<PEERS>,
    /// Of the others the queues that go: of a client that sleeps the one its poll is answered from.
    alone: QueueSet<PEERS>,
    /// The clients behind the group's window, which do not go now ([`Parts::behind`]).
    /// Who waits there asks for nothing, is lent nothing and bars nobody, the station least of all: its
    /// frames are another BSS's.
    behind: PeerSet<PEERS>,
    /// How the group's data goes, where it does first or with one frame ahead.
    group: Goes,
    stand: Stand,
}

/// The queues that ask, as they were worked out in a turn of the intake ([`Engine::asking`]).
struct Asks<const PEERS: usize> {
    /// Those that ask for a turn.
    asking: QueueSet<PEERS>,
    /// Those that something waits for and that a buffer may be granted for, the group's that waits with one frame ahead among
    /// these.
    granted: QueueSet<PEERS>,
}

impl<const PEERS: usize> Asks<PEERS> {
    const EMPTY: Self = Self {
        asking: QueueSet::EMPTY,
        granted: QueueSet::EMPTY,
    };
}

impl<const PEERS: usize> Goers<PEERS> {
    /// Nobody's: a place for them.
    const NOBODY: Self = Self {
        all: PeerSet::EMPTY,
        alone: QueueSet::EMPTY,
        behind: PeerSet::EMPTY,
        group: Goes::Nothing,
        stand: Stand::Section,
    };

    /// Whether `queue` is of those that go, now or behind the group's window.
    fn stands(&self, queue: QueueId<PEERS>) -> bool {
        self.all.has(queue.peer().index()) || self.alone.has(queue)
    }

    /// Whether `queue` goes now.
    fn has(&self, queue: QueueId<PEERS>) -> bool {
        self.stands(queue) && !self.behind.has(queue.peer().index())
    }

    /// The group's queue, while its window is open and it may go ([`Goes::First`]).
    fn first(&self) -> Option<QueueId<PEERS>> {
        (self.group == Goes::First).then(|| QueueId::new(names::group(), GROUP_TID))
    }

    /// The group's queue, while it waits with one frame ahead ([`Goes::Ahead`]).
    fn ahead(&self) -> Option<QueueId<PEERS>> {
        (self.group == Goes::Ahead).then(|| QueueId::new(names::group(), GROUP_TID))
    }
}

/// Whether what was done of a beacon changed whose data goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Beaten {
    AsBefore,
    /// The group's window opened behind it, or the BSS rests behind its switch.
    Changed,
}

/// How long [`Goers`] stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stand {
    /// For the whole section: no client's poll is under way and the group's window is shut, and nobody's
    /// link, key, sleep or radio changes inside an intake but by a beacon, which says so ([`Beaten`]).
    Section,
    /// Until the next step. A poll's answer is chosen of what waits, was raised, lent and laid; it ends as
    /// nothing answers it, and goes on as its frame went. The clients wait behind the window for as long
    /// as a frame of the group lies, is written or is on the air.
    Step,
}

/// Whether frames that are no data of the network's lie in the port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnFrames {
    Lie,
    None,
}

/// Whether the network's answers brought a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Answered {
    /// One was laid at least.
    Laid,
    Nothing,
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

/// How the engine lends the network buffers: the composition's values.
#[derive(Clone, Copy, Debug)]
pub struct Lending {
    /// The most that one section lends, one at the least. It bounds how long the engine holds its level:
    /// what is left of a run is a round that is owed.
    pub section: u8,
    /// The buffers beside the engine's own that a loan past the frames of a queue which had more air
    /// leaves free: for a higher category that asks.
    pub left_free: u8,
}

/// For how many publications of one queue the composition has transmit buffers: its named choice,
/// told where the engine is built ([`OneShare`], [`TwoShares`]).
pub trait Shares: sealed::Shares {
    /// So many.
    const OF_A_QUEUE: usize;
}

/// Buffers for one publication: the next one is gathered out of what the chain on the air leaves, so
/// the air waits between two whole ones, and no frame is lost by it. An image without room for
/// [`TwoShares`] says so.
#[derive(Clone, Copy, Debug)]
pub struct OneShare;

/// Buffers for two publications of the longest chain, for the engine's own frames, and one for the
/// frame that the network writes: a whole publication is gathered while another is on the air.
#[derive(Clone, Copy, Debug)]
pub struct TwoShares;

impl Shares for OneShare {
    const OF_A_QUEUE: usize = 1;
}
impl Shares for TwoShares {
    const OF_A_QUEUE: usize = 2;
}

mod sealed {
    pub trait Shares {}
    impl Shares for super::OneShare {}
    impl Shares for super::TwoShares {}
}

/// What is wrong with a port of `frames` transmit buffers for the shares `Of` of chains of `longest`
/// beside the engine's `own`, if anything.
const fn shares_refusal<Of: Shares>(
    longest: ChainLength,
    own: usize,
    frames: usize,
) -> Option<&'static str> {
    let chains = longest.get().saturating_mul(Of::OF_A_QUEUE);
    if Of::OF_A_QUEUE > 1 && frames < chains.saturating_add(own).saturating_add(1) {
        Some(
            "two shares are twice the longest chain, the engine's own blocks and a frame being written: \
             more transmit buffers, a shorter chain, or OneShare",
        )
    } else {
        None
    }
}

/// The engine type of a handle's methods, of parts `S`.
macro_rules! engine {
    () => {
        Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>
    };
}

/// The part a handle's methods act on.
macro_rules! part {
    () => {
        Part<'r, 'id, P, I, Pace, COUNT, GROUPS, AGREEMENTS, STAGING, WINDOW>
    };
}

/// A station's part.
macro_rules! station {
    () => {
        Part<'r, 'id, P, StationRole, Pace, 1, GROUPS, AGREEMENTS, STAGING, WINDOW>
    };
}

/// An access point's part, whose group key slots are its group's.
macro_rules! access_point {
    () => {
        Part<'r, 'id, P, AccessPointRole, Pace, COUNT, 0, AGREEMENTS, STAGING, WINDOW>
    };
}

/// An engine, lent for what is done to its part `M`.
struct Reach<'a, E, M>(&'a mut E, PhantomData<fn() -> M>);

impl<E, M> Reach<'_, E, M> {
    /// The same, lent on.
    const fn lent(&mut self) -> Reach<'_, E, M> {
        Reach(self.0, PhantomData)
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Has<M>,
    M,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Reach<'_, engine!(), M>
{
    fn part(&self) -> &M {
        self.0.parts.part()
    }

    fn part_mut(&mut self) -> &mut M {
        self.0.parts.part_mut()
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T,
    Pace: RateControl,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfStation<
        'r,
        'id,
        P,
        Pace,
        LENT,
        GROUPS,
        AGREEMENTS,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
        WINDOW,
        T,
    >
{
    /// The engine's relations, checked where it is built: a port stages
    /// into at most the contract's places; the receive window is 1 to the
    /// port's `rx_block_ack_max_window`, and the reorder's frames (the
    /// window) leave a staging place free (`WINDOW < STAGING`).
    pub const GEOMETRY: EngineFits = {
        if let Some(refusal) = engine_refusal(
            (P::STAGING, STAGING),
            WINDOW,
            P::Caps::CAPS.rx_block_ack_max_window,
            P::Caps::CAPS.ampdu.max_subframes,
            (LENT, own_blocks::<StationRole>()),
            (FRAMES, BYTES, P::Caps::CAPS.max_mpdu_length),
        ) {
            panic!("{}", refusal);
        }
        EngineFits(())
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
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfAccessPoint<
        'r,
        'id,
        P,
        Pace,
        PEERS,
        CLIENTS,
        LENT,
        GROUPS,
        AGREEMENTS,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
        WINDOW,
        T,
    >
{
    /// The engine's relations, a station's ([`EngineOfStation::GEOMETRY`]), and that its peers
    /// are the clients and the group.
    pub const GEOMETRY: EngineFits = {
        if let Some(refusal) = engine_refusal(
            (P::STAGING, STAGING),
            WINDOW,
            P::Caps::CAPS.rx_block_ack_max_window,
            P::Caps::CAPS.ampdu.max_subframes,
            (LENT, own_blocks::<AccessPointRole>()),
            (FRAMES, BYTES, P::Caps::CAPS.max_mpdu_length),
        ) {
            panic!("{}", refusal);
        }
        if PEERS != CLIENTS + 1 {
            panic!("the radio's peers are the clients and the group");
        }
        EngineFits(())
    };
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>
{
    /// What the engine's data is now, and the transitions it offers.
    pub const fn data(&mut self) -> EngineData<'_, Self> {
        match self.data {
            Data::Stopped => EngineData::Stopped(StoppedData(self)),
            Data::Rested => EngineData::Rested(RestedData(self)),
            Data::Flowing => EngineData::Flowing(FlowingEngine(self)),
        }
    }

    /// The interface `M`, while the data flows. An engine of one interface has one `M`; one of both
    /// names each ([`EngineOfBoth::station`], [`EngineOfBoth::access_point`]).
    pub fn interface<M: Interface>(&mut self) -> Option<FlowingData<'_, Self, M>>
    where
        S: Has<M>,
    {
        (self.data == Data::Flowing).then_some(FlowingData(Reach(self, PhantomData)))
    }

    /// The receive refusals counted so far, for the crate's search.
    #[cfg(test)]
    pub(crate) const fn rx_refusals(&self) -> RxRefusals {
        self.receive.refusals()
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Whose a peer of the radio is, and its name there: what a controller of both roles
    /// asks of a peer the engine told it of.
    pub fn whose(peer: Peer<PEERS>) -> S::Whose {
        S::whose(peer)
    }

    /// The own addresses of the interfaces are `addresses` from now on, one value of the
    /// radio, given while it is stopped.
    pub fn addresses(&mut self, _stopped: &Stopped<'id>, addresses: S::Addresses) {
        self.parts.addresses(addresses);
    }

    /// The received units the engine holds: waiting for the network, and
    /// retained by the reorder, for the crate's search.
    #[cfg(test)]
    pub(crate) fn rx_held(&self) -> (usize, usize) {
        (self.receive.waiting(), self.parts.retained().get())
    }

    /// The network has MSDUs.
    pub fn offered<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        self.intake(turn)
    }

    /// The round that a section owed ([`Rest::Round`]): the places' waits, then the intake.
    pub fn round<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        let places = self.advance_places(turn);
        places.and(self.intake(turn))
    }

    /// The port's transmit fact: each chain's end, then
    /// the places' waits, then the intake.
    pub fn transmitted<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        self.settled(turn);
        let places = self.advance_places(turn);
        places.and(self.intake(turn))
    }

    /// The ring has units: one receive round.
    pub fn received<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let rest = self.receive_round(turn).rest;
        // A wait the round ended (the air quiet for a key) advances.
        rest.and(self.advance_places(turn))
    }

    /// The network has room again: one receive round, which offers it what waits first.
    pub fn returned<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let rest = self.receive_round(turn).rest;
        // A wait the round ended (the air quiet for a key) advances.
        rest.and(self.advance_places(turn))
    }

    /// [`Self::deadline`] came: a receive round, and the intake, which ends the frames whose time is
    /// over.
    pub fn due<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        let rest = self.receive_round(turn).rest;
        // A wait the round ended (the air quiet for a key) advances.
        let places = self.advance_places(turn);
        rest.and(places).and(self.intake(turn))
    }

    /// Whether a receive round reads the port's ring now. While it drains, the port's receive fact is no work
    /// for a pump: what brings the ring back is the network's room or [`Self::deadline`].
    pub fn reading(&self) -> Reading {
        match self.data {
            Data::Flowing => self.receive.reading(),
            Data::Stopped | Data::Rested => Reading::Reads,
        }
    }

    /// When the engine wants [`Self::due`] though nothing comes: the first moment at which what
    /// waits for the network is late, a hole of a reorder is given up, or an agreement was
    /// idle too long. `None`: nothing of it waits by the clock.
    ///
    /// It is what stands now, whichever section ran last: a pump asks it as it goes to wait
    /// and keeps nothing.
    pub fn deadline(&self) -> Option<Instant> {
        // Of stopped data nothing waits by the clock but what the radio's stop ends.
        let parts = match self.data {
            Data::Flowing => self.parts.deadline(),
            Data::Stopped | Data::Rested => None,
        };
        [self.receive.bound(), parts].into_iter().flatten().min()
    }

    /// Take the network's answers, in their order: a frame it wrote is laid, a buffer it
    /// did not use is free.
    ///
    /// Asked in every state of the data: a buffer comes back after its link ended, or the
    /// data, and then it is nobody's and its frame is lost.
    ///
    /// Longest run: an answer a buffer out, `LENT` at most.
    fn answers<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Answered {
        let mut answered = Answered::Nothing;
        while let Some(answer) = turn.network.answer() {
            let (peer, priorities, room, said) = answer.into_parts();
            // The priorities of a grant all go to its one queue.
            let queue = priorities
                .each()
                .next()
                .and_then(|asked| self.parts.tid(peer, asked))
                .map(|tid| QueueId::new(peer, tid));
            let Said::Written { payload, more } = said else {
                turn.port.unused(room);
                // Less waits than was said. What waits all the same is raised, or marked already.
                if let Some(queue) = queue {
                    self.queues.told(queue, 0);
                }
                continue;
            };
            match self
                .parts
                .lay::<MSDU>(turn.port, peer, room, payload, turn.now)
            {
                Ok(()) => answered = Answered::Laid,
                Err(NotTaken::Refused(reason)) => {
                    report(turn.events, || DataEvent::MsduRefused(reason));
                }
                Err(NotTaken::LeftBehind) => {
                    report(turn.events, || DataEvent::DataLost(DataLoss::LeftBehind));
                }
            }
            // Also of a buffer that is nobody's: its key was removed, and its link holds. A
            // link that began since finds a bit too many at most.
            if let Some(queue) = queue
                && self.parts.link_of(peer).is_some()
            {
                // Those that have a buffer already are told of by its answer.
                let out = turn.port.queue(queue.list()).lent;
                let waits = more.frames().saturating_sub(out.to_u8());
                self.queues.told(queue, waits);
                if waits != 0 {
                    for priority in priorities.each() {
                        self.queues.wait(peer, priority);
                    }
                }
            }
        }
        answered
    }

    /// Take what the network raised. A bit for a peer without a link lies where nobody reads it, and is dropped as a
    /// link begins.
    fn raises<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) {
        turn.network.raised(self.queues.raised());
    }

    /// Put into `asks`, which are empty, the queues that ask for a turn: their data goes, and something waits for one that may
    /// be lent a buffer, or a frame of it is being written or waits in the port; and those a buffer may be granted for.
    ///
    /// Each priority that the network asked for goes the way admission control and its link give it now. One whose
    /// category is closed, and every lower one, has no queue: it waits until that opens, or ends by its age where it lies.
    fn asking(&self, port: &P, goers: &Goers<PEERS>, asks: &mut Asks<PEERS>) {
        let ahead = goers.ahead();
        for asked in self.queues.waits().each() {
            let peer = asked.peer();
            let Some(tid) = self.parts.tid(peer, asked.tid()) else {
                continue;
            };
            let queue = QueueId::new(peer, tid);
            let one_ahead = ahead == Some(queue);
            if !(one_ahead || goers.has(queue)) || self.parts.grantee(queue).is_none() {
                continue;
            }
            asks.granted.insert(queue);
            if !one_ahead {
                asks.asking.insert(queue);
            }
        }
        let held = port.held();
        for queue in held.data.each() {
            if goers.has(queue) && here(port, queue) != 0 {
                asks.asking.insert(queue);
            }
        }
    }

    /// Work out in `goers` whose data goes: every queue of a peer that listens, of a client that sleeps the one its poll is
    /// answered from, and the group's when nobody sleeps or behind a DTIM beacon.
    fn goers(&self, port: &P, goers: &mut Goers<PEERS>) {
        #[cfg(test)]
        self.looks_at_all();
        goers.all = self.parts.plain_go();
        // One that goes alone is of a step.
        if goers.stand == Stand::Step {
            goers.alone = QueueSet::EMPTY;
        }
        goers.behind = self.parts.behind(port);
        goers.group = Goes::Nothing;
        goers.stand = match self.parts.window() {
            WindowIs::Open => Stand::Step,
            WindowIs::Shut => Stand::Section,
        };
        for peer in self.parts.looks_now().each().map(Peer::of_index) {
            let goes = self.parts.goes(peer);
            match goes {
                Goes::Nothing => {}
                Goes::All => goers.all.insert(peer.index()),
                // The group alone goes so.
                Goes::Ahead => goers.group = goes,
                Goes::First => {
                    goers.group = goes;
                    goers.all.insert(peer.index());
                }
                Goes::Reply => goers.stand = Stand::Step,
                Goes::Next => {
                    goers.stand = Stand::Step;
                    if let Some(queue) = self.next_of(port, peer) {
                        goers.alone.insert(queue);
                    }
                }
                Goes::Again(tid) => {
                    goers.stand = Stand::Step;
                    goers.alone.insert(QueueId::new(peer, tid));
                }
            }
        }
    }

    /// The same of `port` anew, which a test compares with what was kept.
    #[cfg(test)]
    fn goers_anew(&self, port: &P) -> Goers<PEERS> {
        let mut goers = Goers::NOBODY;
        self.goers(port, &mut goers);
        goers
    }

    /// `goers` behind a step of the intake that may have changed them: [`Stand`] says of which it cannot.
    fn goers_behind(&self, goers: &mut Goers<PEERS>, port: &P) {
        if goers.stand == Stand::Section {
            #[cfg(test)]
            assert_eq!(*goers, self.goers_anew(port));
            return;
        }
        self.goers(port, goers);
    }

    /// The reference of every walk over [`Parts::looks_now`]: whoever has a link and is not in it is plain.
    #[cfg(test)]
    fn looks_at_all(&self) {
        let (looks, plain) = (self.parts.looks_now(), self.parts.plain_go());
        for peer in self.parts.links_now().each().filter(|at| !looks.has(*at)) {
            let goes = match plain.has(peer) {
                true => Goes::All,
                false => Goes::Nothing,
            };
            let peer = Peer::of_index(peer);
            assert_eq!(self.parts.goes(peer), goes, "{peer:?} was not looked at");
            assert_eq!(
                self.parts.waits_since(peer),
                None,
                "{peer:?} was not looked at"
            );
        }
    }

    /// The queue that answers `peer`'s poll: of the highest access category that has
    /// anything, and there one whose frame is laid or being written (IEEE Std 802.11-2024,
    /// 11.2.3.6, h)). `None` when nothing waits for it.
    fn next_of(&self, port: &P, peer: Peer<PEERS>) -> Option<QueueId<PEERS>> {
        let asked = |asked: &WmmUserPriority| self.queues.waits().has(QueueId::new(peer, *asked));
        let waiting = WmmUserPriority::ALL
            .into_iter()
            .filter(asked)
            .filter_map(|asked| self.parts.tid(peer, asked))
            .filter_map(|tid| self.parts.grantee(QueueId::new(peer, tid)))
            .fold(Priorities::EMPTY, |tids, queue| tids.with(queue.tid()));
        let held = port.held();
        let here = |queue| held.data.has(queue) && here(port, queue) != 0;
        WmmUserPriority::ALL
            .into_iter()
            .map(|tid| QueueId::new(peer, tid))
            .filter(|queue| waiting.has(queue.tid()) || here(*queue))
            .max_by_key(|queue| (precedence(queue.tid()), here(*queue)))
    }

    /// Each poll that nothing is left to answer: one that found nothing, or whose frame was gone
    /// before it went, is answered by a Null, or its client would stay awake until the next beacon
    /// (IEEE Std 802.11-2024, 11.2.3.7). One whose frame went and was withdrawn is over: its client
    /// may have had it, and was told then whether more waited.
    fn end_polls(&mut self, port: &P) {
        let lies = |peer| {
            let mut queues = WmmUserPriority::ALL.into_iter();
            queues.any(|tid| port.queue(QueueId::new(peer, tid).list()).laid.get() != 0)
        };
        for peer in self.parts.looks_now().each().map(Peer::of_index) {
            match self.parts.goes(peer) {
                Goes::Nothing | Goes::All | Goes::Ahead | Goes::First | Goes::Reply => {}
                // A chain of its own from before it slept answers the poll, or misses and does then.
                Goes::Next if self.next_of(port, peer).is_none() && !lies(peer) => {
                    self.parts.poll_is(peer, Retrieval::Empty);
                }
                Goes::Again(tid) if port.queue(QueueId::new(peer, tid).list()).laid.get() == 0 => {
                    self.parts.poll_is(peer, Retrieval::Nothing);
                }
                Goes::Next | Goes::Again(_) => {}
            }
        }
    }

    /// The priorities the network asked for that go to `queue` now.
    fn asked_of(&self, queue: QueueId<PEERS>) -> Priorities {
        let peer = queue.peer();
        WmmUserPriority::ALL
            .into_iter()
            .filter(|asked| self.queues.waits().has(QueueId::new(peer, *asked)))
            .filter(|asked| self.parts.tid(peer, *asked) == Some(queue.tid()))
            .fold(Priorities::EMPTY, Priorities::with)
    }

    /// One receive round over the port.
    fn receive_round<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rounded {
        let sleeper = self.parts.sleeper();
        let rounded = self.receive.round(
            turn.port,
            turn.network,
            turn.told,
            turn.now,
            (self.data, &mut self.parts),
        );
        self.sleeper_was(sleeper, turn.now);
        rounded
    }

    /// A client slept as `sleeper` says before what was just done: when none does any more, the
    /// group's data goes from now on.
    fn sleeper_was(&mut self, sleeper: Sleeper, now: Instant) {
        if (sleeper, self.parts.sleeper()) == (Sleeper::One, Sleeper::None) {
            self.parts.group_goes_from(now);
        }
    }

    /// End the group's link: as [`Reach::unlink`] a peer's.
    fn unlink_group<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) {
        let group = names::group();
        if self.parts.link_of(group).is_none() {
            return;
        }
        turn.network.left(group);
        self.queues.left(group);
        disown(group, turn.port);
        self.parts.unlink_group(turn.port, turn.events);
    }

    /// The gate now, with what may be done to the engine behind it: over an open one the radio is to
    /// leave its channel, over a shut one it arrives on one.
    pub fn gate_now(&mut self) -> EngineGate<'_, 'id, S, Self> {
        let Self {
            gate, parts, stay, ..
        } = self;
        match gate.now() {
            GateNow::Shut(gate) => EngineGate::Shut(ShutEngine {
                gate,
                parts,
                stay,
                engine: PhantomData,
            }),
            GateNow::Open(gate) => EngineGate::Open(OpenEngine {
                gate,
                parts,
                engine: PhantomData,
            }),
            GateNow::Closing(_) => EngineGate::Closing,
        }
    }

    /// Whether somebody waits for the air, for whom a sleep of the radio is to end or not to begin. The network's raise
    /// of a frame pends the data's level, whichever hart it came from, so who asks in each of its passes misses none.
    pub fn waits(&self, port: &P) -> WhoWaits {
        self.parts.waits(port, &self.queues)
    }

    /// What a link's change lets go: a receive round, what waits for the air, the intake.
    fn goes_on<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        let received = self.receive_round(turn).rest;
        let places = self.advance_places(turn);
        received.and(places).and(self.intake(turn))
    }

    /// A pairwise key is to be replaced: read what the ring holds now, so that what
    /// came under it is still judged by its numbers. Afterwards such a frame is
    /// refused ([`RxRefusal::EarlierKey`]), which keeps the two keys apart and loses
    /// the frame.
    ///
    /// What lands meanwhile is not waited for ([`Backlog`]).
    ///
    /// Longest run: the port's `RING` units and one round's staging places more.
    fn read_out<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        let mut backlog = Backlog::of(P::RING);
        loop {
            let round = self.receive_round(turn);
            match backlog.after(round.staged, round.ring) {
                Some(left) => backlog = left,
                None => return round.rest,
            }
        }
    }

    /// The places' waits: the gate's closing polled, the key that waits
    /// written ([`Self::write_waiting`]).
    fn advance_places<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        // Whoever waits for the gate asks it ([`Self::gate_now`]).
        let _: GateNow<'_, 'id> = self.poll_gate(turn.port, turn.now);
        self.write_waiting(turn).unwrap_or(Rest::Event)
    }

    /// What the gate is, a closing one polled.
    fn poll_gate(&mut self, port: &mut P, now: Instant) -> GateNow<'_, 'id> {
        match self.gate.now() {
            GateNow::Closing(closing) => match closing.poll(port, now) {
                Ok(shut) => GateNow::Shut(shut),
                Err(closing) => GateNow::Closing(closing),
            },
            now => now,
        }
    }

    /// Each key's write that waits, once its peer's air is quiet; `None` when nothing was written.
    /// A frame of a key that is gone may land later: the port says so of it. A removal is followed by a round,
    /// whose rest is the answer.
    fn write_waiting<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Option<Rest> {
        // Stopped data writes no key: the radio's stop ends the run's.
        if self.data != Data::Flowing {
            return None;
        }
        let mut rest: Option<Rest> = None;
        for peer in self.parts.key_writes().each().map(Peer::of_index) {
            let Some(Keyed { written, home }) = self.parts.write_key(peer, turn.port, turn.events)
            else {
                continue;
            };
            let after = match written {
                KeyWritten::Removed => self.receive_round(turn).rest,
                KeyWritten::Installed => Rest::Event,
            };
            rest = Some(rest.map_or(after, |before| before.and(after)));
            self.key_home(peer, home);
        }
        rest
    }

    /// The place of `peer`'s key, if one is empty again: it goes home with the end of the command that
    /// brought it, or lies here ([`Self::key_room`]).
    fn key_home(&mut self, peer: Peer<PEERS>, home: Option<EmptyKeyRoom>) {
        if let Some(room) = home.and_then(|room| self.parts.keep(peer, room)) {
            self.parts.lies(peer, room);
        }
    }

    /// The place in which the last key of `peer` came that no command brought, once it is empty: the
    /// key was written, or does not come, and was erased. It is given once, also of stopped data. One
    /// that nobody asks for comes back as the next key is brought ([`EmptyKey::install`]).
    pub fn key_room(&mut self, peer: Peer<PEERS>) -> Option<EmptyKeyRoom> {
        self.parts.key_room(peer)
    }

    /// The intake: take the network's answers and what it raised, level the accounts of the
    /// air among those that ask ([`TxQueues::level`]) and grant buffers, until
    /// it grants none, then publish; again while a publication did something. A round is owed
    /// when the budget ran out with more to grant.
    ///
    /// What the network answers in the turn is laid before the publication, so a chain is as
    /// long as what waits lets it be; an answer that comes later is waited for by nobody.
    ///
    /// The publication behind one is left out where it would find nothing ([`Again`]).
    ///
    /// Longest run: `LENT` + budget lays, the budget's grants, a publication a hardware
    /// queue (a chain is on the air until its end, which no pass brings), and a drop a
    /// frame that waited since before the turn. Then the numbers of the TIDs that are named.
    fn intake<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        let mut budget = self.lending.section.max(1);
        let mut again = Again::Anyway;
        self.parts.quiet_passes(turn.now);
        self.parts.finds_plain();
        let mut goers = Goers::NOBODY;
        self.goers(turn.port, &mut goers);
        let rest = loop {
            let mut answered = Answered::Nothing;
            if self.data == Data::Flowing {
                let beaten = self.parts.beat(turn.port, &self.queues, turn.now);
                if beaten == Beaten::Changed {
                    self.goers(turn.port, &mut goers);
                }
            }
            let granted = loop {
                if self.answers(turn) == Answered::Laid {
                    answered = Answered::Laid;
                }
                self.raises(turn);
                self.goers_behind(&mut goers, turn.port);
                let mut asks = Asks::EMPTY;
                self.asking(turn.port, &goers, &mut asks);
                self.queues.level(&asks.asking);
                match self.grants(turn, (&goers, &mut asks.granted), &mut budget) {
                    Granting::Granted => {}
                    ended => break ended,
                }
            };
            // A poll that finds nothing is known once the network has answered. In a section nobody polled ([`Stand`]).
            if goers.stand == Stand::Step {
                self.end_polls(turn.port);
            }
            // Behind the grants: what the data left the port is the engine's own.
            self.parts.write_own(turn.port, turn.now);
            let did = if again == Again::ByAFrame
                && answered == Answered::Nothing
                && self.parts.own_frames(turn.port) == OwnFrames::None
            {
                self.parts.end_window(turn.port, &self.queues);
                #[cfg(test)]
                assert_eq!(self.publish(turn, &mut goers).0, Publishing::Nothing);
                Publishing::Nothing
            } else {
                let (did, next) = self.publish(turn, &mut goers);
                again = next;
                did
            };
            if did == Publishing::Nothing {
                break match granted {
                    Granting::Owed => Rest::Round,
                    Granting::Granted | Granting::Nothing => Rest::Event,
                };
            }
        };
        // Behind the loop: in it the last buffer of a named TID may come back unused, or its
        // last frame go, and no other call would find its number.
        self.parts.drained(turn.port);
        if self.data == Data::Flowing {
            self.makes_ready(turn, &mut goers);
        }
        rest
    }

    /// How long the front of `queue`'s next frame is, when a buffer may be granted for it, one
    /// of those that take grants: the plane lends for it ([`DataPlane::may_lend`]).
    ///
    /// **A buffer is lent past the frames of a queue that had more air.** A peer whose frames
    /// miss keeps them in the port through all their attempts, and would hold its category's
    /// other peers as long. Such a loan leaves [`Lending::left_free`] buffers beside the engine's own:
    /// a higher category that asks finds them, or finds them taken by others' first publications, as
    /// it would without this. A port of no more buffers than these lends none so.
    ///
    /// **Beside a chain on the air a queue gathers its next one**, its second share, while a whole
    /// publication and the engine's own stay free beside it, or while no higher category asks. One that
    /// asks later may find every buffer taken, and waits for one chain at the most.
    fn grantable(
        &self,
        port: &P,
        (goers, asking): (&Goers<PEERS>, Priorities),
        (queue, beside): (QueueId<PEERS>, Beside),
    ) -> Result<FrontLength, Barred<PEERS>> {
        #[cfg(test)]
        assert!(beside == Beside::Others || Beside::of(port, goers, queue) == Beside::Nobody);
        // The one frame that the group has ahead waits behind nobody's.
        if [goers.ahead(), goers.first()].contains(&Some(queue)) {
            let lent = self.parts.may_lend(port, queue);
            return lent.ok_or(Barred::ByItself);
        }
        let first = goers.first();
        let left = usize::from(self.lending.left_free);
        let spares = port.buffers_free().get() > left.saturating_add(S::OWN_BLOCKS);
        // Behind a DTIM beacon the group's frame goes first whatever is laid beside it, so
        // what is laid meanwhile is ready for the moment that the group has none here.
        let bars = |other: &QueueId<PEERS>| {
            first != Some(*other) && !(spares && self.queues.had_less(queue, *other))
        };
        if self.second_share_waits(port, asking, queue) {
            return Err(Barred::ByItself);
        }
        if beside == Beside::Others {
            // One that holds nothing bars nobody ([`engaged`]).
            let held = port.held();
            let others = held.data.each_of(queue.category());
            let others = others.filter(|other| goers.has(*other));
            if let Some(rival) = others
                .filter(bars)
                .find(|other| *other != queue && engaged(port, *other))
            {
                return Err(Barred::By(rival));
            }
        }
        let lent = self.parts.may_lend(port, queue);
        lent.ok_or(Barred::ByItself)
    }

    /// Whether `queue` has a chain on the air, and what it would gather behind it is a higher
    /// category's, one of `asking`: of the TIDs by which any queue asks.
    fn second_share_waits(&self, port: &P, asking: Priorities, queue: QueueId<PEERS>) -> bool {
        let whole = P::Caps::CAPS.ampdu.max_subframes.get();
        port.queue(queue.list()).out != ChainLength::ZERO
            && port.buffers_free().get() <= whole.saturating_add(S::OWN_BLOCKS)
            && crate::queues::has_higher(asking, queue.category())
    }

    /// Grant the network buffers for what waits, a grant against the `budget`: of the
    /// queues that may have one, the one the air is owed to, as many as its next
    /// publication still takes, then the next. The first grant takes the queue's bits.
    ///
    /// At most `LENT` buffers are out at once, those of links that ended among them.
    ///
    /// **Whoever bars one bars all behind it.** The queues of a category are asked from the one on that had the least air.
    /// One is refused for a rival, whose frame waits or is being written. With buffers to spare that rival had no more air
    /// than the one refused, and so no more than any behind it; without, it bars whoever asks. So it bars them all, but
    /// itself ([`Barred::By`]), and they are not asked. Nothing takes that back in the walk: a loan leaves fewer buffers and
    /// one queue more that bars. A buffer that is given up ([`give_up_held`]) makes one more free, but it is given for the
    /// rival's own turn: who is asked before it is asked before that, and who behind it had at least as much air as it.
    fn grants<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
        of: (&Goers<PEERS>, &mut QueueSet<PEERS>),
        budget: &mut u8,
    ) -> Granting {
        const { Holds::<X::Network, P::Room, PEERS, MSDU, LENT>::PROVEN }
        // The gate's closing stops the intake.
        if self.gate.is() == GateIs::Closing {
            return Granting::Nothing;
        }
        // Nobody may be granted one, or nothing more may be lent: known before anything is worked out of
        // either, and the first before the port walks its buffers for the second.
        let (_, among) = &of;
        if among.is_empty() {
            return Granting::Nothing;
        }
        let out = rooms_out(turn.port);
        if *budget != 0 && out >= LENT {
            #[cfg(test)]
            assert_eq!(
                self.grants_among(turn, of, (budget, out)),
                Granting::Nothing
            );
            return Granting::Nothing;
        }
        self.grants_among(turn, of, (budget, out))
    }

    /// [`Self::grants`], of queues that something waits for, where `out` buffers are out.
    fn grants_among<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
        (goers, among): (&Goers<PEERS>, &mut QueueSet<PEERS>),
        (budget, mut out): (&mut u8, usize),
    ) -> Granting {
        let asking = among.of_any();
        let mut done = Granting::Nothing;
        let first = goers.first();
        #[cfg(test)]
        let mut each = among.clone();
        while let Some(queue) = first_of(first, among, &self.queues) {
            #[cfg(test)]
            self.passes_over(turn.port, (goers, asking), &mut each, Some(queue));
            among.remove(queue);
            let priorities = self.asked_of(queue);
            // As many as are known to wait, one of a queue that only asked. A held client gives a
            // buffer up for the first alone: for a chain it would lose a chain.
            let mut first_of_it = true;
            // Asked once: what is lent here is this queue's, and what is given up is no more there.
            let beside = Beside::of(turn.port, goers, queue);
            // Each turn of it lends a buffer or gives a held client's up; the queue's next
            // publication bounds it.
            loop {
                let front = match self.grantable(turn.port, (goers, asking), (queue, beside)) {
                    Ok(front) => front,
                    Err(Barred::ByItself) => break,
                    Err(Barred::By(rival)) => {
                        // The group's, that waits with one frame ahead, is barred by nobody.
                        among.leave_of(queue.category(), [Some(rival), goers.ahead()]);
                        break;
                    }
                };
                if *budget == 0 {
                    // What is left of a run that began is marked, and the next look finds it owed.
                    return match done {
                        Granting::Granted => done,
                        Granting::Owed | Granting::Nothing => Granting::Owed,
                    };
                }
                // Counted by its caller, and each that is lent here adds one.
                #[cfg(test)]
                assert_eq!(out, turn.port.rooms_out().get());
                if out >= LENT {
                    return done;
                }
                // Before the buffer is taken: without a way it stays the port's, and the queue's bit stands.
                let GrantWay::Free(way) = turn.network.way(queue.peer()) else {
                    return done;
                };
                let room = if spares(turn.port, self.parts.kept_back()) {
                    turn.port.lend(queue, front)
                } else {
                    Err(NoBuffer)
                };
                let Ok(room) = room else {
                    // Whose frames stay when a buffer is short: also a poll's answer behind the window.
                    if first_of_it && give_up_held(turn.port, &mut self.parts, goers, turn.events) {
                        continue;
                    }
                    return done;
                };
                first_of_it = false;
                out = out.saturating_add(1);
                *budget = budget.saturating_sub(1);
                let left = self.queues.takes(queue, priorities);
                way.grant(Grant::new(queue.peer(), priorities, room));
                done = Granting::Granted;
                if left == 0 {
                    break;
                }
            }
        }
        #[cfg(test)]
        self.passes_over(turn.port, (goers, asking), &mut each, None);
        done
    }

    /// The reference of [`Self::grants_among`]: of all that ask, `each` in their order, those in front of `next` were passed
    /// over, and none of them would have been lent a buffer.
    #[cfg(test)]
    fn passes_over(
        &self,
        port: &P,
        (goers, asking): (&Goers<PEERS>, Priorities),
        each: &mut QueueSet<PEERS>,
        next: Option<QueueId<PEERS>>,
    ) {
        while let Some(queue) = first_of(goers.first(), each, &self.queues) {
            each.remove(queue);
            if Some(queue) == next {
                return;
            }
            let beside = Beside::of(port, goers, queue);
            let lent = self.grantable(port, (goers, asking), (queue, beside));
            assert!(lent.is_err(), "{queue:?} was passed over");
            tests::grants::PASSED_OVER.with(|passed| passed.set(passed.get().wrapping_add(1)));
        }
        assert_eq!(next, None, "it asks for nothing");
    }

    /// Publish each access category's lists whose hardware queue is free:
    /// what it did, and whether another behind it may do anything.
    fn publish<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
        goers: &mut Goers<PEERS>,
    ) -> (Publishing, Again) {
        self.parts.end_window(turn.port, &self.queues);
        self.goers_behind(goers, turn.port);
        // The controller's frame goes on a held link too: a handshake is what lets its data go.
        let mut given = QueueSet::EMPTY;
        self.parts.gives(&mut given);
        let given = |queue| given.has(queue);
        let first = goers.first();
        let GateNow::Open(gate) = self.gate.now() else {
            return (Publishing::Nothing, Again::Anyway);
        };
        let (queues, parts) = (&self.queues, &mut self.parts);
        let mut starting = Turns {
            now: turn.now,
            draws: &mut *turn.draws,
        };
        let events = &mut *turn.events;
        // What the engine wrote itself goes first of its category, but behind a chain of the
        // category's data once it missed: whoever does not answer it takes every other turn of the
        // air at most.
        let more = |port: &P, peer: Peer<PEERS>| more_than(queues, port, peer, 0);
        // A beacon goes before everybody, the station of the same radio too, for the two may have
        // one hardware queue.
        // One look at them for the three turns: a publication writes none.
        let lie = parts.own_frames(turn.port);
        let publish_own = |parts: &mut S, port: &mut P, starting: &mut Turns<'_, _>, turn| {
            if lie == OwnFrames::None {
                #[cfg(test)]
                assert_eq!(
                    parts.publish_own(port, &gate, starting, turn, &more),
                    Publishing::Nothing
                );
                return Publishing::Nothing;
            }
            parts.publish_own(port, &gate, starting, turn, &more)
        };
        let beacon = publish_own(parts, turn.port, &mut starting, OwnTurn::Beacon);
        let rest = parts.rest_behind(turn.now);
        let goes = |queue: QueueId<PEERS>| {
            !rest.has(queue.peer().index()) && (goers.has(queue) || given(queue))
        };
        let own = publish_own(parts, turn.port, &mut starting, OwnTurn::First);
        let air = |port: &P, category| port.air(TxContender::Category(category));
        let free = WmmAccessCategory::ALL.map(|category| air(turn.port, category));
        let data = publish_chosen(
            turn.port,
            goes,
            |among| first_of(first, among, queues),
            |port, queue| {
                let form = match parts.goes(queue.peer()) {
                    Goes::Nothing if given(queue) => Form::Given,
                    // The poll ended in this pass, with the frame given up.
                    Goes::Nothing | Goes::Ahead | Goes::Reply => return Attempt::Waits,
                    // While the network writes, on a hart that this level takes from it, a chain of what is
                    // written already would go for each few frames ([`BelowTheLevel`]). Each buffer that is out
                    // comes back, and its answer brings the next look.
                    Goes::All
                        if <<X::Network as Sends<P::Room, PEERS, MSDU>>::Stands as Stands>::PARTIAL
                            == Partial::Waits
                            && matches!(
                                queue.category(),
                                WmmAccessCategory::BestEffort | WmmAccessCategory::Background
                            )
                            && !given(queue)
                            && port.queue(queue.list()).lent.get() != 0 =>
                    {
                        Form::Whole
                    }
                    Goes::All => Form::Fits,
                    Goes::Next | Goes::Again(_) | Goes::First => {
                        let replies = parts.reply_waits(queue.peer());
                        Form::Alone(either(replies, more_than(queues, port, queue.peer(), 1)))
                    }
                };
                parts.attempt(port, &gate, queue, form, &mut starting, events)
            },
        );
        if data == Publishing::Went {
            for (category, before) in WmmAccessCategory::ALL.into_iter().zip(free) {
                if before == HardwareIs::Free && air(turn.port, category) != HardwareIs::Free {
                    parts.data_went(category);
                }
            }
        }
        let missed = publish_own(parts, turn.port, &mut starting, OwnTurn::Missed);
        let did = beacon.and(own).and(data).and(missed);
        // The clients go behind the last of the group's window, a client that sleeps is brought the next
        // when what its poll chose was dropped, and an own frame goes one at a time.
        let again =
            if first.is_some() || self.parts.sleeper() == Sleeper::One || lie == OwnFrames::Lie {
                Again::Anyway
            } else {
                Again::ByAFrame
            };
        (did, again)
    }

    /// Settle every chain the port ended, a chain that is ready behind one going first where it may.
    fn settled<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) {
        let ready = WmmAccessCategory::ALL
            .map(|category| turn.port.ready(TxContender::Category(category)))
            .map(|list| list.and_then(TxList::data));
        let may = self.may_go_next(turn, ready);
        // The chains that are out now, one a hardware queue: one that goes behind an end here has its own
        // in a later section.
        let out = CONTENDERS
            .into_iter()
            .filter(|contender| turn.port.air(*contender) == HardwareIs::Out)
            .count();
        for _ in 0..out {
            let mut starting = Turns {
                now: turn.now,
                draws: &mut *turn.draws,
            };
            let completed = self
                .parts
                .completed(turn.port, may, &mut starting, turn.events);
            let Some(Completed { settled, next }) = completed else {
                break;
            };
            let category = match settled {
                Settled::Data(ended) => {
                    self.queues.charge(ended.queue, ended.cost);
                    self.parts.data_ended(ended.queue.peer(), turn.now);
                    ended.queue.category()
                }
                // It goes at a rate that nothing teaches, and is no data of the peer's: no account
                // of the air has it.
                Settled::Own(_) => continue,
            };
            let of_it = |queue: &QueueId<PEERS>| queue.category() == category;
            if ready.into_iter().flatten().any(|queue| of_it(&queue)) {
                let next = match next {
                    NextIs::NotAsked => NextChain::Unanswered,
                    NextIs::Went(..) => NextChain::Went,
                    NextIs::Missed => NextChain::Missed,
                    NextIs::Held => NextChain::Held,
                };
                report(turn.events, || DataEvent::NextChain(next));
            }
        }
    }

    /// The queues of `ready` whose chain may go now: what a publication asks before it, asked as the
    /// chain ahead has ended and remembered from nowhere. Nothing goes before their data: no beacon,
    /// no window of the group, no frame of the engine's own; their peer listens; the gate is open.
    fn may_go_next<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &Turn<'_, P, X>,
        ready: [Option<QueueId<PEERS>>; 4],
    ) -> [Option<QueueId<PEERS>>; 4] {
        if ready.iter().all(Option::is_none)
            || self.data != Data::Flowing
            || !matches!(self.gate.now(), GateNow::Open(_))
            || self.parts.own_frames(turn.port) == OwnFrames::Lie
            || self.parts.goes(names::group()) == Goes::First
        {
            return [None; 4];
        }
        let behind = self.parts.behind(turn.port);
        let rest = self.parts.rest_behind(turn.now);
        let waits = behind.or(rest);
        ready.map(|queue| {
            queue.filter(|queue| {
                self.parts.goes(queue.peer()) == Goes::All && !waits.has(queue.peer().index())
            })
        })
    }

    /// Of each category with a chain on the air and none ready behind it, make the next publication
    /// ready when it lies whole: when nothing that the network answers or is granted would make it
    /// longer. A shorter one waits for the intake.
    ///
    /// **Whose turn it is** the accounts say among all that have something to go, one whose frames the
    /// network still holds too, with the chain on the air taken as charged already. One who comes to
    /// have less air behind this waits for one chain more, as behind a chain that was published.
    fn makes_ready<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
        goers: &mut Goers<PEERS>,
    ) {
        for category in WmmAccessCategory::ALL {
            let contender = TxContender::Category(category);
            // It is whole when frames of it wait, no buffer is out for more, and none is to be lent.
            let gathered = |queue: QueueId<PEERS>| {
                let now = turn.port.queue(queue.list());
                now.waiting().get() != 0 && now.lent.get() == 0
            };
            if turn.port.air(contender) == HardwareIs::Free
                || turn.port.ready(contender).is_some()
                || !turn.port.held().data.each_of(category).any(gathered)
            {
                continue;
            }
            self.goers_behind(goers, turn.port);
            if goers.first().is_some() {
                return;
            }
            let mut asks = Asks::EMPTY;
            self.asking(turn.port, goers, &mut asks);
            let mut among = QueueSet::EMPTY;
            for queue in asks.asking.each_of(category) {
                among.insert(queue);
            }
            let goes_now = |queue: &QueueId<PEERS>| turn.port.queue(queue.list()).out.get() != 0;
            let out = turn.port.held().data.each_of(category).find(goes_now);
            let next = match out {
                Some(out) if among.each().nth(1).is_some() => {
                    self.queues.level(&asks.asking);
                    let cost = self.parts.costs(out);
                    self.queues.least_air_behind(&among, (out, cost))
                }
                Some(_) | None => self.queues.least_air(&among),
            };
            let Some(queue) = next.filter(|queue| {
                gathered(*queue)
                    && self.parts.goes(queue.peer()) == Goes::All
                    && self.parts.may_lend(turn.port, *queue).is_none()
            }) else {
                continue;
            };
            let mut starting = Turns {
                now: turn.now,
                draws: &mut *turn.draws,
            };
            if self.parts.prepare(turn.port, queue, &mut starting)
                == oer_protocols_ieee80211_contracts_lower_mac::Prepared::Ready
            {
                report(turn.events, || DataEvent::NextChain(NextChain::Ready));
            }
        }
    }
}

/// What a view of a part does through the radio.
impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Reach<'_, engine!(), part!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// End `peer`'s link: the network is told, what is lent for it is nobody's, what the
    /// port holds of it and no chain carries is withdrawn, and its entry is free.
    fn unlink<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        peer: PeerOf<I, COUNT>,
        turn: &mut Turn<'_, P, X>,
    ) {
        let named = peer.peer();
        let sleeper = self.0.parts.sleeper();
        turn.network.left(named);
        self.0.queues.left(named);
        disown(named, turn.port);
        let Engine { receive, parts, .. } = &mut *self.0;
        parts
            .part_mut()
            .ends_link(peer, receive, turn.port, turn.events);
        self.0.sleeper_was(sleeper, turn.now);
    }

    /// Link the free `peer` as `link` says: a copy into the plane once an
    /// association.
    fn link<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        peer: PeerOf<I, COUNT>,
        (link, rates): (NewLink, LinkRates),
        carrying: Carrying,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let LinkRates {
            peer: rates,
            metric,
        } = rates;
        // COPY: the controller is made here and moved into its link with the rest of it, 240 octets of
        // the Espressif one, once an association: it is a part of a variant that is not there before.
        let kept = Kept {
            carriage: Carriage::new(carrying, turn.now),
            accepted: RxDuplicateFilter::new(),
            heard: turn.now,
            verified: turn.now,
            sleep: Sleep::Awake,
            query: Query::Nothing,
            watch: Watch::Nothing,
            rates: Pace::new(self.part().rates, &rates, &P::Caps::CAPS.rates, metric),
            slowest: rates.legacy_rates.slowest(),
        };
        let (station, sleeps) = (link.data.ends.receiver(), link.data.sleeps);
        self.part_mut().plane.link(peer, link, kept, turn.now);
        self.0.queues.left(peer.peer());
        turn.network.linked(peer.peer(), station, sleeps);
        self.0.intake(turn)
    }

    /// A key leaves, or its link did: its write, a receive round, what waits, the intake.
    fn changed<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        let radio = &mut *self.0;
        let received = match radio.write_waiting(turn) {
            Some(rest) => rest,
            None => radio.receive_round(turn).rest,
        };
        let places = radio.advance_places(turn);
        received.and(places).and(radio.intake(turn))
    }

    /// End `peer`'s receive agreements: what they retain goes back
    /// undelivered, counted for `reason`. Its caller opens a receive round after it.
    fn end_agreements<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        peer: PeerOf<I, COUNT>,
        reason: RxRefusal,
        turn: &mut Turn<'_, P, X>,
    ) {
        let Engine { receive, parts, .. } = &mut *self.0;
        let part = parts.part_mut();
        let whose = (peer, peer.peer::<PEERS>().to_u8(), reason);
        receive.end_agreements(turn.port, &mut part.agreements, whose, turn.now);
    }

    /// `peer`'s key is about to be replaced: its receive agreements retain
    /// nothing any more, and what they did goes to the network in its order,
    /// under that key's numbers.
    fn give_up_holes<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        peer: PeerOf<I, COUNT>,
        turn: &mut Turn<'_, P, X>,
    ) {
        let Engine { receive, parts, .. } = &mut *self.0;
        let all = parts.retained();
        let part = parts.part_mut();
        let others = all.less(part.agreements.retained());
        part.agreements.give_up_holes(peer.index(), &mut ());
        receive.deliver_released::<_, _, _, _, _, _, PEERS, _, _, _, _>(
            turn.port,
            part.links(),
            others,
            turn.network,
            turn.told,
            turn.now,
        );
    }

    /// `peer`'s link ended: its pairwise key leaves, once its air is quiet,
    /// and a key that waited does not come. A station's
    /// group keys, which its link brought, are removed; an access point's are
    /// its network's, and outlive a client's link.
    fn end_keys<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        peer: PeerOf<I, COUNT>,
        turn: &mut Turn<'_, P, X>,
    ) {
        let part = self.part_mut();
        let home = part.next_key(peer, None);
        if I::ROLE == VifRole::Station {
            for group in &mut part.groups {
                let _: Option<KeyWritten> = group.remove(turn.port, |_| KeyStays::Leaves);
            }
        }
        self.0.key_home(peer.peer(), home);
    }

    /// What `peer` began in fragments goes on with nothing: its link ends, or
    /// its key is removed. An installation needs no such call: what began
    /// while no key was installed has unprotected parts alone, with which no
    /// protected one goes on.
    fn forget_fragments(&mut self, peer: PeerOf<I, COUNT>) {
        let Engine { receive, parts, .. } = &mut *self.0;
        let part = parts.part();
        if let Some(link) = part.plane.link_of(peer) {
            receive.forget_fragments(part.own.get(), link.ends.receiver());
        }
    }

    /// Name `tid` of `peer`'s link: its intake waits from now.
    ///
    /// # Errors
    ///
    /// The link has no sequence space per TID; nothing changed.
    fn name_tid(&mut self, peer: PeerOf<I, COUNT>, tid: WmmUserPriority) -> Result<(), NoSpace> {
        let linked = self.part_mut().plane.linked_mut(peer);
        let tids = linked.and_then(|linked| linked.numbers.tids_mut());
        tids.ok_or(NoSpace)?.hold = Hold::Draining(tid);
        Ok(())
    }

    /// The hold of `peer`'s named TID ends: its intake goes on.
    fn unhold<X: Surrounds<'id, P, PEERS, MSDU>>(
        mut self,
        peer: PeerOf<I, COUNT>,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        if let Some(linked) = self.part_mut().plane.linked_mut(peer) {
            linked.numbers.unhold();
        }
        self.0.intake(turn)
    }
}

/// What the data of the engine is now: a view of its own place, lent for the step. It is one for
/// every interface: an interface alone begins and ends by its controller's commands.
pub enum EngineData<'a, E> {
    /// The data is stopped: the places of the interfaces rest at the radio's stop.
    Stopped(StoppedData<'a, E>),
    /// The places rest: the data may flow. No rule, key, agreement or link of an
    /// earlier run is left.
    Rested(RestedData<'a, E>),
    /// The data flows.
    Flowing(FlowingEngine<'a, E>),
}

/// The stopped data's handle.
pub struct StoppedData<'a, E>(&'a mut E);

/// The handle of data whose places rest.
pub struct RestedData<'a, E>(&'a mut E);

/// The handle of an engine whose data flows.
pub struct FlowingEngine<'a, E>(&'a mut E);

/// The handle of one interface of it.
pub struct FlowingData<'a, E, M>(Reach<'a, E, M>);

/// What a peer's place is now.
pub enum PeerPlace<'a, E, M: Interface> {
    /// It has no link.
    Free(FreePeer<'a, E, M>),
    /// It has one.
    Linked(LinkedPeer<'a, E, M>),
}

/// A free peer's handle.
pub struct FreePeer<'a, E, M: Interface> {
    engine: Reach<'a, E, M>,
    peer: M::Peer,
}

/// What the engine's gate is now ([`Engine::gate_now`]).
#[derive(Debug)]
pub enum EngineGate<'a, 'id, S, E> {
    Shut(ShutEngine<'a, 'id, S, E>),
    Open(OpenEngine<'a, 'id, S, E>),
    /// Something of ours is on the air yet: whoever waits asks again.
    Closing,
}

/// An engine whose gate is open: the radio stands on a channel, and may leave it.
pub struct OpenEngine<'a, 'id, S, E> {
    gate: OpenGate<'a, 'id>,
    parts: &'a S,
    engine: PhantomData<fn(E)>,
}

/// An engine whose gate is shut: nothing goes, and the radio may be anywhere.
pub struct ShutEngine<'a, 'id, S, E> {
    gate: ShutGate<'a, 'id>,
    parts: &'a mut S,
    stay: &'a mut Stay,
    engine: PhantomData<fn(E)>,
}

impl<S, E> core::fmt::Debug for OpenEngine<'_, '_, S, E> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("OpenEngine")
    }
}

impl<S, E> core::fmt::Debug for ShutEngine<'_, '_, S, E> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("ShutEngine")
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> OpenEngine<'_, 'id, S, engine!()>
{
    /// The radio is to leave its channel as `leaves` says: nothing new goes from now on, and the gate
    /// is shut once the air is quiet. The round that is owed finds a quiet air: no chain's end would
    /// come for it.
    ///
    /// # Errors
    ///
    /// Why it stays ([`Stays`]); nothing changed.
    pub fn leaves(self, leaves: &Leaves, port: &mut P, now: Instant) -> Result<Rest, Stays> {
        self.parts.may_leave(leaves)?;
        let _: ClosingGate<'_, 'id> = self.gate.begin_close(port, now);
        Ok(Rest::Round)
    }
}

impl<'a, 'id, S, E> ShutEngine<'a, 'id, S, E> {
    /// The gate, under which a retune is asked.
    pub const fn gate(&self) -> &ShutGate<'a, 'id> {
        &self.gate
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> ShutEngine<'_, 'id, S, engine!()>
{
    /// The radio stands on a channel as `arrival` says, and the gate opens, by the proof that the
    /// radio runs: what is on its channel goes on, and what is not rests. What it told; the round that
    /// is owed lets the rest go.
    pub fn arrives(
        self,
        arrival: &Arrival,
        running: &Running<'id>,
        port: &mut P,
        now: Instant,
    ) -> (Arrived, Rest) {
        let Self {
            gate, parts, stay, ..
        } = self;
        let leaves = match arrival {
            Arrival::There(leaves) => Some(leaves),
            Arrival::Home | Arrival::Stayed => None,
        };
        *stay = match arrival {
            // Of the same primary: what was laid for this stay goes as well.
            Arrival::There(Leaves::Widens | Leaves::Sleep) | Arrival::Stayed => *stay,
            Arrival::There(Leaves::Station | Leaves::Home | Leaves::Bss(_)) | Arrival::Home => {
                stay.next()
            }
        };
        if let Arrival::Stayed = arrival {
            parts.stayed();
        }
        let next_beacon = parts.radio_is(leaves, *stay, now);
        let _: OpenGate<'_, 'id> = gate.open(port, running);
        (Arrived { next_beacon }, Rest::Round)
    }
}

/// A linked peer's handle.
pub struct LinkedPeer<'a, E, M: Interface> {
    engine: Reach<'a, E, M>,
    peer: M::Peer,
}

/// What a linked peer's named TID is now: one TID at a time is named.
pub enum NamePlace<'a, E, M: Interface> {
    /// No TID is named: one may be.
    Unnamed(UnnamedTids<'a, E, M>),
    /// A TID was named: its intake waits, and its number is named
    /// ([`NamePlace::Named`]) once the port's places hold nothing of it.
    Draining(DrainingTid<'a, E, M>),
    /// Its number is named: its intake waits for the agreement's start on
    /// it or for the controller's release.
    Named(NamedTid<'a, E, M>),
}

/// The handle of a link with no TID named.
pub struct UnnamedTids<'a, E, M: Interface> {
    engine: Reach<'a, E, M>,
    peer: M::Peer,
}

/// The handle of a named TID whose number is not named yet.
pub struct DrainingTid<'a, E, M: Interface> {
    engine: Reach<'a, E, M>,
    peer: M::Peer,
    tid: WmmUserPriority,
}

/// The handle of a named TID whose number is named.
pub struct NamedTid<'a, E, M: Interface> {
    engine: Reach<'a, E, M>,
    peer: M::Peer,
    tid: WmmUserPriority,
    number: SequenceNumber,
}

/// What an interface's receive rule is now ([`FlowingData::rule`]).
pub enum ReceiveRule<'a, 'id, I> {
    /// None is set.
    Off(NoRule<'a, 'id, I>),
    /// One is.
    Set(SetRule<'a, 'id, I>),
}

/// The place of a rule that is not set.
pub struct NoRule<'a, 'id, I> {
    off: RuleOff<'a, 'id, I>,
    own: IndividualAddress,
    bss: &'a mut Option<NamedBss>,
}

/// The place of a set rule.
pub struct SetRule<'a, 'id, I> {
    set: RuleSet<'a, 'id, I>,
    bss: &'a mut Option<NamedBss>,
}

/// The BSS that a station's `rule` names, whose access point it is linked to or joins; `None` where it names none.
fn bss_of<I: InterfaceRole, K>(rule: &I::Receive<K>) -> Option<NamedBss> {
    match I::receives(rule) {
        ReceivesOf::Station(StationReceive::Bss { network, .. }) => Some(network),
        ReceivesOf::Station(StationReceive::OtherBssManagement) | ReceivesOf::AccessPoint(_) => {
            None
        }
    }
}

impl<'id, I: InterfaceRole> NoRule<'_, 'id, I> {
    /// Set `rule` on `port`, at the interface's own address, its protected frames treated as
    /// `protection` says.
    pub fn set<P: ControlCommands<'id>>(
        self,
        rule: &I::Receive<P::Caps>,
        protection: InterfaceProtection,
        port: &mut P,
    ) {
        *self.bss = bss_of::<I, _>(rule);
        let _: RuleSet<'_, 'id, I> = self.off.set(port, self.own, rule, protection);
    }
}

impl<'id, I: InterfaceRole> SetRule<'_, 'id, I> {
    /// `rule` and `protection` hold from now on.
    pub fn change<P: ControlCommands<'id>>(
        &mut self,
        rule: &I::Receive<P::Caps>,
        protection: InterfaceProtection,
        port: &mut P,
    ) {
        *self.bss = bss_of::<I, _>(rule);
        self.set.change(port, rule, protection);
    }

    /// End the rule: the address and the rule leave the hardware.
    pub fn end<P: ControlCommands<'id>>(self, port: &mut P) {
        *self.bss = None;
        let _: RuleOff<'_, 'id, I> = self.set.end(port);
    }
}

/// What a linked peer's key place is now.
pub enum KeyPlace<'a, E, M: Interface> {
    /// Empty, and no write waits: a key may be installed.
    Empty(EmptyKey<'a, E, M>),
    /// A key is installed, and no write waits: it may be renewed or removed.
    Installed(InstalledKey<'a, E, M>),
    /// A key's write (its installation, its renewal or its removal) waits for
    /// the peer's air.
    Writing(WritingKey<'a, E>),
}

/// The empty key place's handle.
pub struct EmptyKey<'a, E, M: Interface> {
    engine: Reach<'a, E, M>,
    peer: M::Peer,
}

/// The handle of the place of an installed key.
pub struct InstalledKey<'a, E, M: Interface> {
    engine: Reach<'a, E, M>,
    peer: M::Peer,
}

/// The handle of a key's place whose write waits: it offers no transition.
pub struct WritingKey<'a, E>(PhantomData<&'a mut E>);

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> FlowingData<'a, engine!(), part!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The receive refusals counted so far, by reason.
    pub fn refusals(&self) -> RxRefusals {
        self.0.0.receive.refusals()
    }

    /// How often a receive agreement's window waited no more for the holes before a unit, since
    /// the unit lies in the last of the port's few long places: what comes of the holes later is late.
    pub fn windows_moved(&self) -> u16 {
        self.0.0.receive.windows_moved()
    }

    /// The units of which the network got a part before the rest, and what it did not get of them.
    pub fn units_in_parts(&self) -> UnitsInParts {
        self.0.0.receive.in_parts()
    }

    /// `peer`'s place.
    fn peer(&mut self, peer: PeerOf<I, COUNT>) -> PeerPlace<'_, engine!(), part!()> {
        let engine = self.0.lent();
        if engine.part().plane.linked(peer).is_some() {
            PeerPlace::Linked(LinkedPeer { engine, peer })
        } else {
            PeerPlace::Free(FreePeer { engine, peer })
        }
    }

    /// The interface's receive rule: what of the air reaches it. It is the controller's to
    /// give; until it is set the hardware holds neither the interface's address nor a rule, and
    /// receives nothing for it. The stop of its interface ends it, and the radio's ([`StoppedData::rest`]).
    pub fn rule(&mut self) -> ReceiveRule<'_, 'id, I> {
        let part = self.0.part_mut();
        let (own, bss) = (part.own, &mut part.names_bss);
        match part.rule.now() {
            RuleNow::Off(off) => ReceiveRule::Off(NoRule { off, own, bss }),
            RuleNow::Set(set) => ReceiveRule::Set(SetRule { set, bss }),
        }
    }

    /// Lend the gate's view and the port to `act`, then look at what waits for a quiet air and
    /// make the intake's pass, in which what `act` let go goes: what `act` answered, and the
    /// rest of both. A gate that closes over a quiet air is shut in this call: no chain's end
    /// would come for it. `act` opens the shut gate by the controller's half of
    /// the run, begins an open gate's closing, which ends as
    /// the gate says it is shut ([`Engine::gate_now`]), or makes a retune's request under the shut
    /// gate.
    pub fn gate<X: Surrounds<'id, P, PEERS, MSDU>, O>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
        act: impl FnOnce(GateNow<'_, 'id>, &mut P) -> O,
    ) -> (O, Rest) {
        let engine = &mut *self.0.0;
        let answer = act(engine.gate.now(), turn.port);
        let places = engine.advance_places(turn);
        (answer, places.and(engine.intake(turn)))
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> LinkedPeer<'a, engine!(), part!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// End the link: what waits for it is the network's to end, and its keys end with it.
    /// The group's are removed at once; the pairwise key is, once nothing
    /// written under it is on the air ([`KeyPlace::Empty`]), its frames refused from now on, also those still in
    /// the ring. A link made anew finds no
    /// key of this one: whoever has the last network's group key, which is
    /// each of its clients, is not heard on the next.
    pub fn unlink<X: Surrounds<'id, P, PEERS, MSDU>>(self, turn: &mut Turn<'_, P, X>) -> Rest {
        let Self { mut engine, peer } = self;
        engine.end_agreements(peer, RxRefusal::NoLink, turn);
        engine.unlink(peer, turn);
        engine.end_keys(peer, turn);
        engine.changed(turn)
    }

    /// Change the linked entry, then run a receive round (a hold or its
    /// release changes what the units that wait may do: a held link's are
    /// refused at the head, and the head's bound stays armed) and the
    /// intake. The handle borrows the engine, so the peer is linked while
    /// the handle lives.
    fn change<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
        change: impl FnOnce(&mut Linked<Kept<Pace>>),
    ) -> Rest {
        let sleeper = self.engine.0.parts.sleeper();
        if let Some(linked) = self.engine.part_mut().plane.linked_mut(self.peer) {
            change(linked);
        }
        self.engine.0.sleeper_was(sleeper, turn.now);
        self.engine.0.goes_on(turn)
    }

    /// Hold the link's data.
    ///
    /// A client that is held holds back no group: it has no keys yet and hears none. So the hold
    /// of the last sleeper lets the group's frames go at once. That is right for keys, and wrong
    /// for a radio that is away, whose access point rests as a whole and not client by client.
    pub fn hold<X: Surrounds<'id, P, PEERS, MSDU>>(&mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        let now = turn.now;
        self.change(turn, |linked| linked.kept.carriage.hold(now))
    }

    /// Let it go again.
    pub fn release<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let now = turn.now;
        self.change(turn, |linked| linked.carries(now))
    }

    /// The peer's name over the radio: the network's and the queues'.
    pub fn peer(&self) -> Peer<PEERS> {
        self.peer.peer()
    }

    /// The TID's transmit agreement ended: what was sent under it and not acknowledged is not sent
    /// again ([`Linked::agreement_ended`]).
    pub fn tx_agreement_ended<X: Surrounds<'id, P, PEERS, MSDU>>(
        &mut self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let queue = self.peer.queue(tid).id();
        if let Some(linked) = self.engine.part_mut().plane.linked_mut(self.peer) {
            linked.agreement_ended(queue, turn.port, turn.events);
        }
        self.engine.0.intake(turn)
    }

    /// The key's place.
    pub fn key(&mut self) -> KeyPlace<'_, engine!(), part!()> {
        let (engine, peer) = (self.engine.lent(), self.peer);
        LinkedPeer { engine, peer }.into_key()
    }

    /// The key's place, the peer given for it.
    fn into_key(self) -> KeyPlace<'a, engine!(), part!()> {
        let Self { engine, peer } = self;
        match engine.part().keys.place(peer.index()).is() {
            KeyIs::Empty => KeyPlace::Empty(EmptyKey { engine, peer }),
            KeyIs::Installed => KeyPlace::Installed(InstalledKey { engine, peer }),
            KeyIs::Writing => KeyPlace::Writing(WritingKey(PhantomData)),
        }
    }

    /// The place of the link's named TID.
    pub fn naming(&mut self) -> NamePlace<'_, engine!(), part!()> {
        let hold = self
            .engine
            .part()
            .plane
            .linked(self.peer)
            .map_or(Hold::Nothing, |linked| linked.numbers.hold());
        let (engine, peer) = (self.engine.lent(), self.peer);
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

    /// The link's state, for the crate's search.
    #[cfg(test)]
    pub(crate) fn is_held(&mut self) -> bool {
        self.engine
            .part()
            .plane
            .linked(self.peer)
            .is_some_and(|linked| linked.kept.carriage.is() == Carrying::Held)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> UnnamedTids<'a, engine!(), part!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Name `tid`: its intake waits from now, and its number is named
    /// ([`NamePlace::Named`]) once the port's places hold nothing of it, at
    /// once when they hold nothing now. The number is not taken: the TID's
    /// first data MPDU after carries it.
    ///
    /// # Errors
    ///
    /// The link has no TID's space: its peer did not negotiate QoS. Nothing
    /// changed.
    pub fn name<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        tid: WmmUserPriority,
        turn: &mut Turn<'_, P, X>,
    ) -> Result<Rest, NoSpace> {
        let Self { mut engine, peer } = self;
        engine.name_tid(peer, tid)?;
        Ok(engine.0.intake(turn))
    }
}
impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> DrainingTid<'a, engine!(), part!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The named TID.
    pub const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    /// The controller releases the name before its number was named: the
    /// TID's intake goes on.
    pub fn release<X: Surrounds<'id, P, PEERS, MSDU>>(self, turn: &mut Turn<'_, P, X>) -> Rest {
        self.engine.unhold(self.peer, turn)
    }
}
impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> NamedTid<'a, engine!(), part!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The named TID.
    pub const fn tid(&self) -> WmmUserPriority {
        self.tid
    }

    /// The number named: the one its next data MPDU carries.
    pub const fn number(&self) -> SequenceNumber {
        self.number
    }

    /// The controller releases the name (the exchange that carried the
    /// number was refused or failed): the TID's intake goes on, its first
    /// data MPDU carrying the number.
    pub fn release<X: Surrounds<'id, P, PEERS, MSDU>>(self, turn: &mut Turn<'_, P, X>) -> Rest {
        self.engine.unhold(self.peer, turn)
    }

    /// The named TID's transmit agreement is operational with a window of
    /// `size`. Its head is the number named: the ADDBA Request's
    /// Starting Sequence Number, which the peer counts from (IEEE Std
    /// 802.11-2024, 10.25.2). The name's hold ends.
    pub fn tx_agreement<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        size: BlockAckWindow,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let Self {
            mut engine,
            peer,
            tid,
            number,
        } = self;
        let window = TxWindow::new(number, size);
        let plane = &mut engine.part_mut().plane;
        if let Some(linked) = plane.linked_mut(peer) {
            linked.agreement(tid, window, turn.port);
        }
        engine.unhold(peer, turn)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> RestedData<'a, engine!()>
{
    /// The data flows: the frames to each interface that has a rule are read, at its own address, at
    /// an access point a stranger's too. An interface begins by its controller's command and hears
    /// nothing before it.
    ///
    /// `_running` proves that the radio runs: what the data writes from here (a key, an agreement, a
    /// rule) reaches a MAC that holds it, until the data stops, which comes before the radio's stop.
    pub fn flows(self, _running: &Running<'id>) -> FlowingEngine<'a, engine!()> {
        let Self(engine) = self;
        engine.data = Data::Flowing;
        FlowingEngine(engine)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> FlowingEngine<'a, engine!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The interface `M` ([`Engine::interface`]).
    pub const fn interface<M: Interface>(&mut self) -> FlowingData<'_, engine!(), M>
    where
        S: Has<M>,
    {
        FlowingData(Reach(self.0, PhantomData))
    }

    /// Stop the data of every interface at once, before the radio stops: every link ends, what is
    /// lent for it is nobody's and what the port holds of it on a free hardware queue is withdrawn,
    /// what waits for the network and what the reorders retain go back. Nothing waits for the
    /// air: a chain on it settles as it ends, or as the radio's stop ends it.
    ///
    /// Of the rules, the keys, the agreements and the TSF nothing is written: the radio's stop,
    /// which comes next, ends them, and the places rest behind it ([`StoppedData::rest`]). An
    /// interface that stops while the radio goes on stops whole, by its controller's command
    /// ([`StationCommand::Stop`], [`BssCommand::Stop`]).
    pub fn stop<X: Surrounds<'id, P, PEERS, MSDU>>(self, turn: &mut Turn<'_, P, X>) -> Rest {
        let Self(engine) = self;
        for peer in engine.parts.links_now().each().map(Peer::of_index) {
            turn.network.left(peer);
            engine.queues.left(peer);
            disown(peer, turn.port);
            let Engine { parts, receive, .. } = &mut *engine;
            parts.ends_link(peer, receive, turn.port, turn.events);
        }
        // A key that waits is not written any more.
        for peer in Peer::every() {
            let home = engine.parts.forget_key(peer);
            engine.key_home(peer, home);
        }
        let Engine { parts, receive, .. } = &mut *engine;
        parts.stops(receive, turn.port, turn.now);
        engine.data = Data::Stopped;
        engine.goes_on(turn)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> StoppedData<'a, engine!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The radio stopped: every place of every interface rests by the radio's `Stopped`,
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
        let Self(engine) = self;
        rest_chains::<P, E, PEERS, BYTES, FRAMES>(port, events);
        for peer in Peer::<PEERS>::every() {
            for tid in WmmUserPriority::ALL {
                let _: Withdrawn = withdraw_queue(QueueId::new(peer, tid), port, events);
            }
        }
        engine.parts.rests(stopped, port);
        engine.data = Data::Rested;
        engine.gate.rest(stopped);
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<station!()>,
    Pace: RateControl,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> FreePeer<'a, engine!(), station!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the access point: the plane takes the link's data state and its
    /// numbers. While the gate is open its data
    /// goes from this call on, or waits, as `carrying` says.
    pub fn link<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        link: StationLink<P::Caps>,
        carrying: Carrying,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let Self { mut engine, peer } = self;
        let StationLink { bss, link, rates } = link;
        engine.part_mut().plane.join(bss);
        engine.link(peer, (link, rates), carrying, turn)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<access_point!()>,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> FreePeer<'a, engine!(), access_point!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the client; its data goes from this call on, or waits, as
    /// `carrying` says.
    pub fn link<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        link: ClientLink,
        carrying: Carrying,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let Self { mut engine, peer } = self;
        let ClientLink { link, rates } = link;
        // A link's numbers begin with it: its receiver knows none of them before.
        let link = NewLink {
            data: link,
            first: SequenceNumber::ZERO,
        };
        engine.link(peer, (link, rates), carrying, turn)
    }
}

/// Whom a station's data goes to: its access point alone.
impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<station!()>,
    Pace: RateControl,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> FlowingData<'a, engine!(), station!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The place of its access point.
    pub fn access_point(&mut self) -> PeerPlace<'_, engine!(), station!()> {
        self.peer(PeerOf::ACCESS_POINT)
    }
}

/// Whom an access point's data goes to: its clients.
impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<access_point!()>,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> FlowingData<'a, engine!(), access_point!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The place of `client`.
    pub fn client(&mut self, client: Client<COUNT>) -> PeerPlace<'_, engine!(), access_point!()> {
        self.peer(client)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> EmptyKey<'a, engine!(), part!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Install `key` as the link's: the peer's data waits, and once no chain
    /// of it is on the air the key is written; then what the port holds
    /// unpublished of the peer is withdrawn and the key is the link's
    /// ([`KeyPlace::Installed`]).
    ///
    /// Its frames are counted from the first: the port says of a frame of another
    /// installation that it is of an earlier key.
    ///
    /// The place of an earlier key that was not asked for ([`Engine::key_room`]) comes back.
    pub fn install<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        key: KeyRoom,
        turn: &mut Turn<'_, P, X>,
    ) -> (Rest, Option<EmptyKeyRoom>) {
        let Self { mut engine, peer } = self;
        // Written at once when the peer's air is quiet.
        let part = engine.part_mut();
        let earlier = part.keys.change(peer.index()).take_home();
        let home = part.next_key(peer, Some(key));
        engine.0.key_home(peer.peer(), home);
        let places = engine.0.advance_places(turn);
        (places.and(engine.0.intake(turn)), earlier)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<part!()>,
    I: Commanding,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> InstalledKey<'a, engine!(), part!()>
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
    /// ([`KeyPlace::Empty`]). Protected data finds
    /// no key from then on and is refused, sent or received, also a frame that came
    /// under this one and is read later.
    pub fn remove<X: Surrounds<'id, P, PEERS, MSDU>>(mut self, turn: &mut Turn<'_, P, X>) -> Rest {
        // What the agreements retain was received under the key.
        self.engine
            .end_agreements(self.peer, RxRefusal::EarlierKey, turn);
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
    /// is on the air the old key is removed and `key` installed right after it
    /// ([`KeyPlace::Installed`]). A frame of
    /// the old key that is read after that, one that ran at the write among them, is
    /// refused as an earlier key's: counted
    /// under the new one its high packet number would bar the new key's frames.
    ///
    /// The place of an earlier key that was not asked for ([`Engine::key_room`]) comes back.
    ///
    /// Longest run: that of the ring's reading.
    pub fn renew<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        key: KeyRoom,
        turn: &mut Turn<'_, P, X>,
    ) -> (Rest, Option<EmptyKeyRoom>) {
        let Self { mut engine, peer } = self;
        // No unit is judged by the numbers of a key it did not come under: all
        // that came under this one is judged now.
        let read = engine.0.read_out(turn);
        engine.give_up_holes(peer, turn);
        let slot = engine.part_mut().keys.change(peer.index());
        let earlier = slot.take_home();
        let left = Self { engine, peer }.leaves(Some(key), turn);
        (read.and(left), earlier)
    }

    /// The installed key leaves, for `next` when there is one.
    fn leaves<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        next: Option<KeyRoom>,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let Self { mut engine, peer } = self;
        let home = engine.part_mut().next_key(peer, next);
        engine.0.key_home(peer.peer(), home);
        // What the fragments' contexts hold was received under the key.
        engine.forget_fragments(peer);
        engine.changed(turn)
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, 1, BYTES, FRAMES, Layout = StationLayout<GROUPS, AGREEMENTS>>,
    T,
    Pace: RateControl,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfStation<
        'r,
        'id,
        P,
        Pace,
        LENT,
        GROUPS,
        AGREEMENTS,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
        WINDOW,
        T,
    >
{
    /// The engine of stopped data, made in `room`, where it stays, once of its
    /// interface's `rights` and the installation's `gate`, which it holds for
    /// the installation's life: the plane, the peers' pairwise key places, the
    /// group slots, the receive agreements and the rule. The first of the pair names for how many
    /// publications of a queue the port has buffers ([`Shares`]). It takes at most
    /// the grants of `lending`, its receive half under
    /// `policy`, the composition's, its interface at `own` until another address is given
    /// ([`Engine::addresses`]).
    pub fn place<Of: Shares, const CONTEXTS: usize>(
        room: &'r mut MaybeUninit<RoomOf<Self>>,
        (_, lending): (Of, Lending),
        policy: ReceivePolicy,
        (own, interface): (IndividualAddress, PolicyOf<P::Caps, Pace>),
        rights: InterfaceRights<'id, StationRole, 1, GROUPS, AGREEMENTS>,
        gate: TransmitGate<'id>,
        fragments: &'r mut [FragmentContext; CONTEXTS],
    ) -> Occupied<'r, Self> {
        let EngineRoom {
            engine,
            receive,
            queues,
            parts: (part, ()),
        } = room.write(Self::EMPTY);
        let parts = (
            Part::new(part, own, interface, rights, policy.gap),
            StationLane::new(),
        );
        let radio = (receive, queues);
        const {
            if let Some(refusal) = shares_refusal::<Of>(
                P::Caps::CAPS.ampdu.max_subframes,
                own_blocks::<StationRole>(),
                FRAMES,
            ) {
                panic!("{}", refusal);
            }
        }
        let fits = Self::GEOMETRY;
        Occupied::fill(
            engine,
            Self::with(radio, parts, lending, policy, gate, fragments, fits),
        )
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES, Layout = AccessPointLayout<CLIENTS, GROUPS, AGREEMENTS>>,
    T: AccessPointTickets,
    Pace: RateControl,
    const PEERS: usize,
    const CLIENTS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfAccessPoint<
        'r,
        'id,
        P,
        Pace,
        PEERS,
        CLIENTS,
        LENT,
        GROUPS,
        AGREEMENTS,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
        WINDOW,
        T,
    >
{
    /// The engine of stopped data, made in `room`, where it stays, once of its
    /// interface's `rights` and the installation's `gate`, which it holds for
    /// the installation's life: the plane, the peers' pairwise key places, the
    /// group slots, the receive agreements and the rule. The first of the pair names for how many
    /// publications of a queue the port has buffers ([`Shares`]). It takes at most
    /// the grants of `lending`, its receive half under
    /// `policy`, the composition's, its interface at `own` until another address is given
    /// ([`Engine::addresses`]).
    pub fn place<Of: Shares, const CONTEXTS: usize>(
        room: &'r mut MaybeUninit<RoomOf<Self>>,
        (_, lending): (Of, Lending),
        policy: ReceivePolicy,
        (own, interface): (IndividualAddress, PolicyOf<P::Caps, Pace>),
        rights: InterfaceRights<'id, AccessPointRole, CLIENTS, GROUPS, AGREEMENTS>,
        gate: TransmitGate<'id>,
        fragments: &'r mut [FragmentContext; CONTEXTS],
    ) -> Occupied<'r, Self> {
        let (rights, groups) = without_groups(rights);
        let EngineRoom {
            engine,
            receive,
            queues,
            parts: (part, group, lane),
        } = room.write(Self::EMPTY);
        let parts = (
            Part::new(part, own, interface, rights, policy.gap),
            GroupPeer::new(group, groups),
            AccessPointLane::new(lane),
        );
        let radio = (receive, queues);
        const {
            if let Some(refusal) = shares_refusal::<Of>(
                P::Caps::CAPS.ampdu.max_subframes,
                own_blocks::<AccessPointRole>(),
                FRAMES,
            ) {
                panic!("{}", refusal);
            }
        }
        let fits = Self::GEOMETRY;
        Occupied::fill(
            engine,
            Self::with(radio, parts, lending, policy, gate, fragments, fits),
        )
    }

    /// The access point's interface, while the data flows.
    pub fn access_point(
        &mut self,
    ) -> Option<
        FlowingData<
            '_,
            Self,
            Part<'r, 'id, P, AccessPointRole, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
        >,
    > {
        self.interface()
    }
}

/// The rights of an access point's interface, and its group key slots, which are its group's.
fn without_groups<'id, const CLIENTS: usize, const GROUPS: usize, const AGREEMENTS: usize>(
    rights: InterfaceRights<'id, AccessPointRole, CLIENTS, GROUPS, AGREEMENTS>,
) -> (
    InterfaceRights<'id, AccessPointRole, CLIENTS, 0, AGREEMENTS>,
    [GroupSlot<'id, AccessPointRole>; GROUPS],
) {
    let InterfaceRights {
        pairwise,
        groups,
        agreements,
        receive,
        tsf,
    } = rights;
    let interface = InterfaceRights {
        pairwise,
        groups: [],
        agreements,
        receive,
        tsf,
    };
    (interface, groups)
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<
            'id,
            PEERS,
            BYTES,
            FRAMES,
            Layout = BothLayout<CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS>,
        >,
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
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfBoth<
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
{
    /// The engine's relations, a station's
    /// ([`EngineOfStation::GEOMETRY`]), and that its peers are the station's one, the
    /// clients and the group. Each interface's window leaves a place free, and both windows together
    /// retain no more than one of them: past that the oldest hole of both gives way.
    pub const GEOMETRY: EngineFits = {
        if let Some(refusal) = engine_refusal(
            (P::STAGING, STAGING),
            WINDOW,
            P::Caps::CAPS.rx_block_ack_max_window,
            P::Caps::CAPS.ampdu.max_subframes,
            (
                LENT,
                own_blocks::<StationRole>().wrapping_add(own_blocks::<AccessPointRole>()),
            ),
            (FRAMES, BYTES, P::Caps::CAPS.max_mpdu_length),
        ) {
            panic!("{}", refusal);
        }
        if PEERS != CLIENTS + 2 {
            panic!("the radio's peers are the station's one, the clients and the group");
        }
        EngineFits(())
    };

    /// The engine of both, as [`EngineOfStation::place`]: the station's policy and rights first,
    /// then the access point's.
    pub fn place<Of: Shares, const CONTEXTS: usize>(
        room: &'r mut MaybeUninit<RoomOf<Self>>,
        (_, lending): (Of, Lending),
        policy: ReceivePolicy,
        (own, station, access_point): BothPolicies<P::Caps, Pace>,
        (station_rights, access_point_rights): (
            InterfaceRights<'id, StationRole, 1, STATION_GROUPS, STATION_AGREEMENTS>,
            InterfaceRights<'id, AccessPointRole, CLIENTS, GROUPS, AGREEMENTS>,
        ),
        gate: TransmitGate<'id>,
        fragments: &'r mut [FragmentContext; CONTEXTS],
    ) -> Occupied<'r, Self> {
        let (access_point_rights, groups) = without_groups(access_point_rights);
        let EngineRoom {
            engine,
            receive,
            queues,
            parts: (station_room, access_point_room, group, (), lane),
        } = room.write(Self::EMPTY);
        let parts = (
            Part::new(
                station_room,
                own.station(),
                station,
                station_rights,
                policy.gap,
            ),
            Part::new(
                access_point_room,
                own.access_point(),
                access_point,
                access_point_rights,
                policy.gap,
            ),
            GroupPeer::new(group, groups),
            StationLane::new(),
            AccessPointLane::new(lane),
        );
        let radio = (receive, queues);
        const {
            if let Some(refusal) = shares_refusal::<Of>(
                P::Caps::CAPS.ampdu.max_subframes,
                own_blocks::<StationRole>().wrapping_add(own_blocks::<AccessPointRole>()),
                FRAMES,
            ) {
                panic!("{}", refusal);
            }
        }
        let fits = Self::GEOMETRY;
        Occupied::fill(
            engine,
            Self::with(radio, parts, lending, policy, gate, fragments, fits),
        )
    }

    /// The station's interface, while the data flows.
    pub fn station(
        &mut self,
    ) -> Option<
        FlowingData<
            '_,
            Self,
            Part<
                'r,
                'id,
                P,
                StationRole,
                Pace,
                1,
                STATION_GROUPS,
                STATION_AGREEMENTS,
                STAGING,
                WINDOW,
            >,
        >,
    > {
        self.interface()
    }

    /// The access point's interface, while the data flows.
    pub fn access_point(
        &mut self,
    ) -> Option<
        FlowingData<
            '_,
            Self,
            Part<'r, 'id, P, AccessPointRole, Pace, CLIENTS, 0, AGREEMENTS, STAGING, WINDOW>,
        >,
    > {
        self.interface()
    }
}

impl<
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S,
    const PEERS: usize,
    const LENT: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> Engine<'r, 'id, P, S, PEERS, LENT, MSDU, BYTES, FRAMES, STAGING>
{
    /// The radio of `parts`, its own tables made in their places.
    fn with<const CONTEXTS: usize>(
        (receive, queues): (
            &'r mut ReceiveRoom<'r, 'id, P::Held, STAGING>,
            &'r mut MaybeUninit<TxQueues<PEERS>>,
        ),
        parts: S,
        lending: Lending,
        policy: ReceivePolicy,
        gate: TransmitGate<'id>,
        fragments: &'r mut [FragmentContext; CONTEXTS],
        fits: EngineFits,
    ) -> Self {
        Self {
            lending,
            gate,
            stay: Stay::FIRST,
            data: Data::Rested,
            receive: Receive::new(
                receive,
                (policy.late, policy.first),
                Fragments::new(fragments, policy.reassembly),
            ),
            queues: Occupied::fill(queues, const { TxQueues::new() }),
            parts,
            _fits: fits,
            port: PhantomData,
        }
    }
}

/// What an access point's group is now.
enum GroupPlaceNow<'a, E, G, M> {
    /// It has no link: nothing goes to it.
    Free(FreeGroup<'a, E, G, M>),
    Linked(LinkedGroup<'a, E, G, M>),
}

/// The handle of a group without a link.
struct FreeGroup<'a, E, G, M>(Reach<'a, E, G>, PhantomData<fn() -> M>);

/// A linked group's handle.
struct LinkedGroup<'a, E, G, M>(Reach<'a, E, G>, PhantomData<fn() -> M>);

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<access_point!()>,
    Pace: RateControl,
    const PEERS: usize,
    const COUNT: usize,
    const LENT: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
> FlowingData<'a, engine!(), access_point!()>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// The place of its group: whom it sends to at once, and no client.
    fn group<const GROUPS: usize>(
        &mut self,
    ) -> GroupPlaceNow<'_, engine!(), GroupPeer<'id, GROUPS>, access_point!()>
    where
        S: Has<GroupPeer<'id, GROUPS>>,
    {
        let reach = Reach::<_, GroupPeer<'id, GROUPS>>(&mut *self.0.0, PhantomData);
        if reach.part().link_of().is_some() {
            GroupPlaceNow::Linked(LinkedGroup(reach, PhantomData))
        } else {
            GroupPlaceNow::Free(FreeGroup(reach, PhantomData))
        }
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<GroupPeer<'id, GROUPS>>,
    M,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> FreeGroup<'a, engine!(), GroupPeer<'id, GROUPS>, M>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// Link the group. Its data goes from this call on, a protected group's once its key is
    /// installed ([`LinkedGroup::key`]).
    pub fn link<X: Surrounds<'id, P, PEERS, MSDU>>(
        self,
        link: NewGroupLink,
        turn: &mut Turn<'_, P, X>,
    ) -> Rest {
        let Self(mut engine, _) = self;
        engine.part_mut().link(link, turn.now);
        engine.0.queues.left(names::group());
        turn.network
            .linked(names::group(), GROUP_ADDRESS, Duration::ZERO);
        engine.0.intake(turn)
    }
}

impl<
    'a,
    'r,
    'id: 'r,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING> + Has<GroupPeer<'id, GROUPS>>,
    M,
    const PEERS: usize,
    const LENT: usize,
    const GROUPS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
> LinkedGroup<'a, engine!(), GroupPeer<'id, GROUPS>, M>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    /// End the link: what waits for the group is the network's to end, and its key leaves with
    /// it.
    pub fn unlink<X: Surrounds<'id, P, PEERS, MSDU>>(self, turn: &mut Turn<'_, P, X>) -> Rest {
        let Self(engine, _) = self;
        engine.0.unlink_group(turn);
        engine.0.goes_on(turn)
    }

    /// The place of the group's key.
    pub fn key(&mut self) -> GroupTxKeyPlace<'_, 'id> {
        self.0.part_mut().key_now()
    }
}

/// Why no buffer is lent for a queue ([`Engine::grantable`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Barred<const PEERS: usize> {
    /// By what is so of itself: its next publication lies whole, or what it would gather is a higher category's.
    ByItself,
    /// By this queue of its category, which bars all behind it too, but itself.
    By(QueueId<PEERS>),
}

/// Whether another queue of a category holds anything in the port beside one of it, and may go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Beside {
    Nobody,
    Others,
}

impl Beside {
    fn of<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        port: &P,
        goers: &Goers<PEERS>,
        queue: QueueId<PEERS>,
    ) -> Self
    where
        P: EngineTx<'id, PEERS, BYTES, FRAMES>,
    {
        let held = port.held();
        let all = held.data.each_of(queue.category());
        let mut all = all.filter(|other| goers.has(*other));
        if all.any(|other| other != queue) {
            Self::Others
        } else {
            Self::Nobody
        }
    }
}

/// How many buffers are out, by the port's walk over all of them.
fn rooms_out<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(port: &P) -> usize
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    #[cfg(test)]
    tests::grants::BOOK_WALKS.with(|walks| walks.set(walks.get().wrapping_add(1)));
    port.rooms_out().get()
}

/// The queue of `among` whose turn it is: the group's behind a DTIM beacon, before the station's
/// too, else the one that the air is owed to. So the window is as long as the group's own
/// frames, and all pay for it alike.
fn first_of<const PEERS: usize>(
    first: Option<QueueId<PEERS>>,
    among: &QueueSet<PEERS>,
    queues: &TxQueues<PEERS>,
) -> Option<QueueId<PEERS>> {
    first
        .filter(|queue| among.has(*queue))
        .or_else(|| queues.least_air(among))
}

/// Whether one of the two waits.
const fn either(one: BufferedTraffic, other: BufferedTraffic) -> BufferedTraffic {
    match one {
        BufferedTraffic::Buffered => BufferedTraffic::Buffered,
        BufferedTraffic::Clear => other,
    }
}

/// Whether anything waits for `peer` beside `without` frames that are laid: at the
/// network, in a buffer being written, or in the port and not on the air.
fn more_than<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    queues: &TxQueues<PEERS>,
    port: &P,
    peer: Peer<PEERS>,
    without: usize,
) -> BufferedTraffic
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let held = port.held();
    let laid = WmmUserPriority::ALL
        .into_iter()
        .map(|tid| QueueId::new(peer, tid))
        .filter(|queue| held.data.has(*queue))
        .map(|queue| here(port, queue))
        .fold(0, usize::saturating_add);
    if queues.waits().of(peer) || laid > without {
        BufferedTraffic::Buffered
    } else {
        BufferedTraffic::Clear
    }
}

/// The frames of `queue` that wait in the port, and the buffers lent for more.
fn here<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    queue: QueueId<PEERS>,
) -> usize
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    let now = port.queue(queue.list());
    now.waiting().get().saturating_add(now.lent.get())
}

/// Withdraw what waits in the own lists of the interface of role `I`: it stops.
fn withdraw_own<
    'id,
    I: InterfaceRole,
    P,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>(
    port: &mut P,
) where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    for list in TxList::own(I::ROLE) {
        for _ in 0..FRAMES {
            if port.withdraw(list).is_none() {
                break;
            }
        }
    }
}

/// Whether the port has a buffer for the network beside those that it keeps back
/// ([`Parts::kept_back`]).
fn spares<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    kept_back: usize,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    port.buffers_free().get() > kept_back
}

/// No buffer is free: of the peers that are held or sleep the one that waits longest
/// gives one, its oldest frame of the lowest access category it has laid.
/// The frame is lost, as told; whether one was taken. Its TID's window moves past it.
///
/// Of a queue whose chain is on the air none is taken: the chain's frames are older, and
/// the window would pass them. Its end makes them ask again.
///
/// Nor is one taken of a queue with a frame of the controller's: that one's buffer is the controller's, and would not come to
/// the network, and the same frame would be given anew and taken again.
///
/// Nor is one taken of a queue of `goers`, which a client's poll is answered from. Its other
/// queues give theirs: the answer may wait for a buffer itself, and with every buffer the
/// client's own nobody would ever be sent anything.
///
/// Such a peer's frames stay in the port, since their memory went home
/// as they were laid: without this, enough sleepers would leave no buffer
/// to anyone.
///
/// SOURCE: IEEE Std 802.11-2024, 11.2.3.6, k) (an access point may
/// delete what it buffers when buffers are short). The bound of
/// 11.2.3.10, the station's Listen Interval, is of a deletion for age;
/// the time here only orders the clients.
#[cold]
#[inline(never)]
fn give_up_held<
    'id,
    P,
    S,
    E: EventSink<DataEvent>,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
>(
    port: &mut P,
    parts: &mut S,
    goers: &Goers<PEERS>,
    events: &mut E,
) -> bool
where
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
{
    let mut given = QueueSet::EMPTY;
    parts.given(&mut given);
    let laid = |peer: Peer<PEERS>| {
        WmmUserPriority::ALL
            .into_iter()
            .map(move |tid| QueueId::new(peer, tid))
            .filter(|queue| {
                let now = port.queue(queue.list());
                !goers.stands(*queue)
                    && !given.has(*queue)
                    && now.waiting().get() != 0
                    && now.out.get() == 0
            })
            .min_by_key(|queue| precedence(queue.tid()))
    };
    let peers = parts.looks_now().each().map(Peer::of_index);
    let longest = peers
        .filter_map(|peer| Some((parts.waits_since(peer)?, laid(peer)?)))
        .min_by_key(|(since, _)| *since);
    let Some((_, queue)) = longest else {
        return false;
    };
    let Some(record) = port.withdraw(queue.list()) else {
        return false;
    };
    if let What::Msdu(_) = record.what {
        report(events, || DataEvent::DataLost(DataLoss::HeldTooLong));
    }
    parts.gave_up(queue, &record);
    true
}

/// The lanes of `receive` that took a number, for the search's key: the
/// rest are as they began.
#[cfg(test)]
fn taken_lanes(receive: &CcmpRxReplayState) -> std::string::String {
    (0..16)
        .filter_map(Tid::new)
        .map(|lane| (lane, receive.highest(lane)))
        .filter(|(_, highest)| highest.value() != 0)
        .map(|(lane, highest)| std::format!(" {lane:?}:{}", highest.value()))
        .collect()
}

#[cfg(test)]
impl<Pace> Kept<Pace> {
    /// What is kept of a peer, named.
    fn key(&self) -> std::string::String {
        std::format!(
            "{:?} {:?} {:?} {:?}",
            (self.query, self.watch),
            // When it was heard last, verified or not, no section reads, and no search holds two peers, whose
            // order would tell; nor has one two that sleep.
            match self.sleep {
                Sleep::Awake => None,
                Sleep::Asleep { poll, letter, .. } => Some((poll, letter)),
            },
            (
                self.carriage.is(),
                matches!(
                    self.carriage,
                    Carriage::Held {
                        waits: HeldFor::Went,
                        ..
                    }
                ),
                matches!(
                    self.carriage,
                    Carriage::Held {
                        waits: HeldFor::Leaves | HeldFor::Silence(_, Behind::Leaves),
                        ..
                    }
                ),
                self.carriage.is_silent(),
            ),
            // A filter that accepted nothing is as any other.
            (self.accepted != RxDuplicateFilter::new()).then_some(self.accepted)
        )
    }
}

impl<Pace> Linked<Kept<Pace>> {
    /// Its client polled at `now`: one frame is owed it, of what is kept for it or of the highest
    /// access category that has data, which says whether more waits, and again after a miss, within
    /// its plan. A poll asks for nothing while the answer of an earlier one is on its way, of a
    /// client that listens or is held, and when nothing waits.
    fn polled(&mut self, now: Instant) {
        if self.kept.carriage == Carriage::Carrying
            && let Sleep::Asleep {
                poll: poll @ Retrieval::Nothing,
                ..
            } = &mut self.kept.sleep
        {
            *poll = Retrieval::Owed;
            self.goes_from(now);
        }
    }

    /// The station is home at `now`: its link's data goes, or does behind a silence.
    fn is_home(&mut self, now: Instant) {
        if let Carriage::Held {
            waits: HeldFor::Silence(_, behind),
            ..
        } = &mut self.kept.carriage
        {
            *behind = Behind::Carries;
        } else {
            self.carries(now);
        }
    }

    /// What a silence of the kind `of` waited for came: whether there was one, behind which what the link
    /// has goes from `now` on.
    fn is_over(&mut self, of: Silence, now: Instant) -> bool {
        let ends = self.kept.carriage.is_over(of);
        if ends {
            self.goes_from(now);
        }
        ends
    }

    /// The link's data goes from `now` on, whatever it was held for.
    fn carries(&mut self, now: Instant) {
        if self.kept.carriage != Carriage::Carrying {
            self.kept.carriage = Carriage::Carrying;
            self.goes_from(now);
        }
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
    'r,
    'id: 'r,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    T,
    Pace: RateControl,
    const LENT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const MSDU: usize,
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfStation<
        'r,
        'id,
        P,
        Pace,
        LENT,
        GROUPS,
        AGREEMENTS,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
        WINDOW,
        T,
    >
{
    /// The engine's whole state, read from its private fields, for the
    /// search that merges equal states.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a `String` takes every write"
    )]
    pub(crate) fn key(&self) -> std::string::String {
        use core::fmt::Write;
        let (part, _) = &self.parts;
        let mut key = std::format!(
            "{}|{}|{}|{:?} {}|",
            self.lending.section,
            match self.data {
                Data::Stopped => "stopped",
                Data::Rested => "rested",
                Data::Flowing => "flowing",
            },
            self.receive.key(&[part.agreements.deadline()]),
            self.gate.is(),
            part.key(),
        );
        let _ = write!(key, "{}", self.queues.key());
        key
    }
}

#[cfg(test)]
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
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfAccessPoint<
        'r,
        'id,
        P,
        Pace,
        PEERS,
        CLIENTS,
        LENT,
        GROUPS,
        AGREEMENTS,
        MSDU,
        BYTES,
        FRAMES,
        STAGING,
        WINDOW,
        T,
    >
{
    /// The engine's whole state, read from its private fields, for the
    /// search that merges equal states.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a `String` takes every write"
    )]
    pub(crate) fn key(&self) -> std::string::String {
        use core::fmt::Write;
        let (part, group, _) = &self.parts;
        let mut key = std::format!(
            "{}|{}|{}|{:?} {} {}|",
            self.lending.section,
            match self.data {
                Data::Stopped => "stopped",
                Data::Rested => "rested",
                Data::Flowing => "flowing",
            },
            self.receive.key(&[part.agreements.deadline()]),
            self.gate.is(),
            part.key(),
            group.key(),
        );
        let _ = write!(key, "{}", self.queues.key());
        key
    }
}

#[cfg(test)]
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
    const BYTES: usize,
    const FRAMES: usize,
    const STAGING: usize,
    const WINDOW: usize,
>
    EngineOfBoth<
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
{
    /// The engine's whole state, as an engine's of one interface.
    pub(crate) fn key(&self) -> std::string::String {
        let (station, access_point, group, ..) = &self.parts;
        std::format!(
            "{}|{:?}|{}|{:?} {}|{}|{}|{}",
            self.lending.section,
            self.data,
            self.receive.key(&[
                station.agreements.deadline(),
                access_point.agreements.deadline()
            ]),
            self.gate.is(),
            station.key(),
            access_point.key(),
            group.key(),
            self.queues.key()
        )
    }
}

mod access_point;
mod beacons;
mod end;
mod given;
mod group;
mod idles;
mod keys;
mod part;
mod permit;
mod radio;
mod rates;
mod receive;
mod room;
mod senders;
mod station;
pub use crate::own::GIVEN_FRAMES;
use access_point::AccessPointLane;
pub use access_point::{
    AccessPointCommanded, AccessPointEnd, AccessPointTickets, BSS_COMMANDS, BssCommand, BssEnd,
    BssEndWord, BssFacts, BssKeyRoom, BssKeys, BssRoom, BssSwitch, BssTickets, BssWord,
    ClientCommand, ClientEnd, ClientEndWord, ClientReading, ClientRoom, ClientWord,
    EmptyBssKeyRoom, EmptyBssRoom, EmptyClientRoom, FrameTicket, FrameTo, NotStarted, QueryCommand,
    QueryEnd, QueryWord, Starts, Switches, WatchCommand, WatchEnd, WatchWord, bss_kind,
};
pub use beacons::BssSays;
pub use end::{AccessPointRoom, EitherEnd, GivesBack};
use group::{GROUP_ADDRESS, GROUP_TID, GroupTxKeyPlace, NewGroupLink, Sleeper, WindowIs};
pub use group::{GroupPeer, GroupWindow};
pub use idles::Idles;
pub use keys::{EmptyKeyRoom, KeyRoom, NewKey};
use keys::{KeyIs, Keyed};
use part::{AccessPointParts, Both, Data, Has, Interface, StationParts, disown};
pub use part::{BothAddresses, Part, Parts, SaysHow, Turns};
pub use permit::Permit;
pub(crate) use radio::LiesFor;
use radio::Stay;
pub use radio::{Announced, Arrival, Arrived, FrameGoes, Leaves, Stays, WhoWaits};
pub use receive::{Reading, RxRefusal, RxRefusals, UnitsInParts};
use receive::{Receive, ReceiveRoom, Ring, Rounded};
use room::EngineRoom;
pub use room::{RoomOf, Roomed};
pub use station::{
    Done, EmptyGroupRoom, EmptyLinkRoom, EmptyRooms, EndWord, FrameClass, FrameEnd, FrameKeys,
    FrameOrder, GivenFrame, GroupRoom, GroupWord, Keys, LetGo, LinkFacts, LinkRoom,
    STATION_COMMANDS, StationCommand, StationCommanded, StationEnd, StationIs, StationLane,
    StationTickets, StationWord, Then, TicketOf, Unsent, Watched, kind,
};

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::MSDU;
