//! The engine's receive half (`design/engine-contract-2026-11-15.md`, D7;
//! `design/engine-model-rx.py`; `design/zero-copy-2026-11-17.md`): every
//! section that touches received units opens one round over the port's
//! receive and closes it.
//!
//! A unit stays in the port's staging place from the ring's service to its
//! return. In a round the engine reads each staged unit in place and routes
//! it, first to the interface it is for, by its header (`OwnAddresses::whose`):
//! nobody's goes back, counted ([`RxRefusal::Foreign`]). Then
//! a management frame and EAPOL to the interface's controller, lent
//! with a ticket ([`Told::heard`]); a data frame of a linked
//! peer to the network; anything else back to the ring at the round's
//! close. The ring is read in every round: a management frame, EAPOL and a
//! BlockAckReq pass at once, whatever waits for the network.
//!
//! Of the frames of one key and one lane the network and the controller get
//! each packet number once, in rising order, and of a peer's retries one.
//! The hardware decrypts a frame and checks its integrity; it compares no
//! packet number and hides no duplicate. A data frame of a link passes, in
//! this order:
//!
//! - the port's evidence and the installed key its CCMP header names
//!   ([`RxRefusal::Unverified`], [`RxRefusal::NoKey`]);
//! - the duplicate filter and a look at its lane's highest packet number
//!   ([`RxRefusal::Duplicate`], [`RxRefusal::Replayed`]), which change
//!   nothing: a frame that would be refused later moves no window;
//! - the reorder, when an agreement orders it. A frame that lies behind the
//!   window with a packet number above every one taken is not old: the window
//!   is wrong, and goes to the frame ([`Age::Newest`]);
//! - as it leaves the reorder, the commit of its packet number to the lane,
//!   and of its Sequence Control to the filter.
//!
//! A fragment passes the same checks and is then copied into its MSDU's
//! context ([`Fragments`]): its unit goes back at the round's close, and the
//! MSDU, once whole, is offered to the network as one frame to copy. One of
//! a TID that an agreement orders is refused: it has no place in the
//! window, and its packet number would bar the frames the reorder holds.
//!
//! An unprotected EAPOL frame of a protected link goes from the ring to the
//! controller beside all of this: anybody can have sent it, so it takes no
//! number of a window and leaves nothing in the filter.
//!
//! A data unit for the network is read whole once, and nothing is written into it: it is lent
//! to the network, an A-MSDU as one ([`LentData`]), while that has room to borrow, else each MSDU is
//! copied into the network's storage while it has room for a copy, else it
//! waits, taken, behind what already waits, in the order of the moment each
//! began to wait, an interface's in a line of their own:
//!
//! - a unit waits in the last place as in any other. From there on no round reads the ring ([`Reading::Drains`])
//!   until nobody waits for a network: what the ring has no buffer for is not acknowledged, and its
//!   sender has it yet;
//! - a unit is copied an MSDU at a time, over as many rounds as the network needs: how many it has
//!   is never a reason to refuse it;
//! - a unit that lies in the last of the port's few long places is not lent to the network: it waits
//!   and is copied as any other, but only while the port's ring does not stand for its place: then what is
//!   left of it is refused ([`RxRefusal::NoPlaceToWait`], and [`UnitsInParts::gave_way`] beside it); and
//!   behind a hole of its agreement the
//!   window waits no more and begins at it (`FlowingData::windows_moved`);
//! - the windows of all agreements together retain no more than one window's units
//!   ([`Parts::MOST_RETAINED`]): a newcomer past that makes the agreement whose hole is the oldest, of all
//!   peers' of every interface, stop waiting:
//!   what it retained behind the hole goes;
//! - so does one that the reorder retains in the last place, for a port of so few places that what is lent beside
//!   a window takes them all;
//! - a unit that waited `late` (the composition's policy value) from its
//!   own moment is refused at the head ([`RxRefusal::Late`]), every late
//!   head in one round;
//! - a waiting unit of a link the controller holds is refused when it
//!   reaches the head ([`RxRefusal::LinkHeld`]).

use crate::network::{
    CopiesFrames, First, Gives, GivesPlaces, LendsUnit, Receives, Room, TakesNone,
};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_lower_mac::{
    Aggregation, DataPlanePort, InterfaceRole, Lendable, PhyRate, ReceivePort, Received,
    Rest as PortRest, Round, RxCryptoStatus, RxEvidence, RxHead, RxHeader, RxMeta, RxMetadata,
    UnitHandle, VifRole,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::RateControl;
use oer_protocols_ieee80211_wire::ccmp::{
    CCMP_HEADER_LEN, CcmpHeader, CcmpKeyId, CcmpPacketNumber, GroupKeyId,
};
use oer_protocols_ieee80211_wire::data::{DataInterfaceRole, amsdu_of_body, msdu_of_body};
use oer_protocols_ieee80211_wire::security::LinkProtection;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

use super::part::Parts;
use super::senders::{Checks, Hears, HeldData, KeyName, Opens, RxPeer, Sender, Senders};
use super::{Agreements, Carrying, Data, EnginePort, FrameOf, NamedBss, Peer, Readers, Rest, Told};
use crate::heard::{Class, Heard, Stranger, Units};
use crate::lent::{LentData, Msdus, Span};
use crate::names::PeerOf;
use crate::plane::AsksAgain;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_wire::channel::Channel;

mod pressure;
use oer_protocols_ieee80211_contracts_lower_mac::{Ieee80211Capabilities, PortRates};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{
    Age, Arrival, Carried, RxArrival, RxDisposition, RxLane, RxOffer, RxReplyOwed, Stay,
};
use oer_protocols_ieee80211_core_upper_mac::duplicate::RetrySubfield;
use oer_protocols_ieee80211_core_upper_mac::fragmentation::{
    CONTEXTS, Fragment, Fragments, Joined, Lane, MoreFragments, WholeMsdu,
};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    BlockAckAction, DelbaInitiator, parse_block_ack_action, parse_compressed_block_ack_request,
};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::Tid;
use pressure::{
    Decision, Frees, Kind, Lies, Link, Need, Part, Places, Pressure, Slotted, Stands, Takes, Then,
    Unit,
};

/// Whether the rounds read the ring.
///
/// It is left when a unit that waits for a network takes the last place, and read again when none waits. Between
/// the two both ways look alike, and it stays what it was: read a unit at a time as places come free, the ring
/// would cost a round a unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reading {
    /// A round takes as many units as there are places.
    Reads,
    /// The ring is left: what waits goes first, as its network has room or its time is over.
    Drains,
}

/// Why a received unit was not delivered: the counts a controller reads
/// ([`super::FlowingData::refusals`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RxRefusal {
    /// A data frame of a link the controller holds.
    LinkHeld,
    /// A unit that the reorder held as its peer's link ended. One of a peer that has no link comes
    /// to no delivery: what brings one there keeps it from happening.
    NoLink,
    /// The ring stood for the long place that it waited in: the MAC acknowledged it, so it is lost to the peer.
    NoPlaceToWait,
    /// It waited for the network the composition's `late` from the moment
    /// it began to wait.
    Late,
    /// A frame that is for none of the interfaces whose data flows: another receiver's, one
    /// whose direction is not our role's, one that says that we sent it.
    Foreign,
    /// Protected data without the port's evidence of its integrity, or
    /// unprotected data other than EAPOL on a protected link.
    Unverified,
    /// Protected by a key that is not installed here: none is, or its CCMP
    /// header names another than its address asks for.
    NoKey,
    /// Verified under a key that has left its place since, removed or replaced: the
    /// frame ran, or lay in the ring, as the key was written. Its packet number is of
    /// that key's counters and of no other's: a receiver keeps a set of replay counters
    /// for each PTKSA and each GTKSA (IEEE Std 802.11-2024, 12.5.2.4.4, a). Counted
    /// under the present key it would bar every frame of it with a lower number. So is one that the
    /// reorder held as the key was removed.
    EarlierKey,
    /// A packet number of its key and lane already taken, or below one.
    Replayed,
    /// A retry of the last frame taken from the peer in its sequence space.
    Duplicate,
    /// A group frame this interface sent, back from its access point.
    Own,
    /// An A-MSDU with EAPOL among its MSDUs: EAPOL is the controller's and
    /// comes alone, so nothing of the unit is delivered.
    AggregatedEapol,
    /// A fragment that joins no MSDU: a group's, an A-MSDU's, one of a TID
    /// an agreement orders, one that goes on with nothing or does not follow
    /// what came before; or the last of an MSDU that is no Ethernet frame
    /// for the network.
    Fragment,
    /// Data whose MSDU does not decapsulate: no RFC 1042 header, a
    /// truncated A-MSDU.
    Undecapsulable,
    /// An A-MSDU with an MSDU that its frame may not carry, by the MSDU's own addresses:
    /// nothing of the unit is delivered. So whoever holds the group's key reaches nobody
    /// alone, and a client sends in its own name only.
    AmsduAddresses,
    /// Of a Block Ack agreement that this end does not have, by its Ack Policy: its peer is told so
    /// by a DELBA.
    NoAgreement,
    /// The reorder gave it back: an old frame or a duplicate.
    Reorder,
}

/// The receive refusals counted by reason, each saturating. A unit that came as far as the network's
/// line counts there for each of its MSDUs that the network did not get, any other for one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RxRefusals {
    pub link_held: u16,
    pub no_link: u16,
    pub no_place_to_wait: u16,
    pub late: u16,
    pub foreign: u16,
    pub unverified: u16,
    pub no_key: u16,
    pub earlier_key: u16,
    pub replayed: u16,
    pub duplicate: u16,
    pub own: u16,
    pub aggregated_eapol: u16,
    pub fragment: u16,
    pub undecapsulable: u16,
    pub amsdu_addresses: u16,
    pub no_agreement: u16,
    pub reorder: u16,
}

impl RxRefusals {
    /// One more refusal for `reason`.
    pub fn count(&mut self, reason: RxRefusal) {
        self.count_each(reason, 1);
    }

    /// As many as `msdus` more for `reason`.
    fn count_each(&mut self, reason: RxRefusal, msdus: u16) {
        let count = match reason {
            RxRefusal::LinkHeld => &mut self.link_held,
            RxRefusal::NoLink => &mut self.no_link,
            RxRefusal::NoPlaceToWait => &mut self.no_place_to_wait,
            RxRefusal::Late => &mut self.late,
            RxRefusal::Foreign => &mut self.foreign,
            RxRefusal::Unverified => &mut self.unverified,
            RxRefusal::NoKey => &mut self.no_key,
            RxRefusal::EarlierKey => &mut self.earlier_key,
            RxRefusal::Replayed => &mut self.replayed,
            RxRefusal::Duplicate => &mut self.duplicate,
            RxRefusal::Own => &mut self.own,
            RxRefusal::AggregatedEapol => &mut self.aggregated_eapol,
            RxRefusal::Fragment => &mut self.fragment,
            RxRefusal::Undecapsulable => &mut self.undecapsulable,
            RxRefusal::AmsduAddresses => &mut self.amsdu_addresses,
            RxRefusal::NoAgreement => &mut self.no_agreement,
            RxRefusal::Reorder => &mut self.reorder,
        };
        *count = count.saturating_add(msdus);
    }
}

/// The units of which the network got a part before the rest, each count saturating.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UnitsInParts {
    /// Those units.
    pub begun: u16,
    /// Their MSDUs that the network did not get.
    pub lost: u16,
    /// The MSDUs, of a unit that was begun or not, that were refused since the ring stood for the long place
    /// that it waited in. They are among [`RxRefusals::no_place_to_wait`] too.
    pub gave_way: u16,
}

/// What a round did, for the section that opened it.
pub struct Rounded {
    /// What comes after it.
    pub(super) rest: Rest,
    /// The units it staged from the ring.
    pub(super) staged: usize,
    /// Whether the ring held more.
    pub(super) ring: Ring,
}

/// What a round left in the port's ring.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ring {
    /// Nothing.
    Empty,
    /// Units, or it was not read to its end.
    Holds,
}

/// An interface as a receive round reads it: its links and their keys, and its peers'
/// receive agreements.
pub(super) struct Links<
    'a,
    'r,
    'id,
    I: InterfaceRole,
    Pace: RateControl,
    K: Ieee80211Capabilities,
    H: 'r,
    const COUNT: usize,
    const GROUPS: usize,
    const BANKS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> {
    pub(super) senders: Senders<'a, 'r, 'id, K, I, Pace, COUNT, GROUPS>,
    pub(super) agreements: &'a mut Agreements<'r, 'id, I, K, H, COUNT, BANKS, STAGING, WINDOW>,
}

impl<
    'id,
    I,
    K,
    H,
    Pace: RateControl,
    const COUNT: usize,
    const GROUPS: usize,
    const BANKS: usize,
    const STAGING: usize,
    const WINDOW: usize,
> Links<'_, '_, 'id, I, Pace, K, H, COUNT, GROUPS, BANKS, STAGING, WINDOW>
where
    I: InterfaceRole,
    K: Ieee80211Capabilities,
{
    /// The agreements' waits at the round's instant: a gap that ran out, an agreement
    /// nothing came under for its timeout.
    pub(super) fn tick<P, N, C, const PEERS: usize>(
        self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) where
        P: DataPlanePort<'id, Caps = K>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
    {
        let owed = self
            .agreements
            .tick(section.round.link(), section.now, &mut ());
        section.replies(owed);
    }
}

/// The pressure rule over what this half offers: units in their staging places,
/// and MSDUs whole in their contexts.
type Waiting<'r, 'id, H, const STAGING: usize> =
    Pressure<UnitHandle<'id, H>, WholeMsdu<'r>, STAGING, CONTEXTS>;

/// What the rule decided of either.
type Decided<'r, 'id, H, C, S, const PEERS: usize> =
    Decision<Lendable<'id, H>, UnitHandle<'id, H>, WholeMsdu<'r>, Msdus, Peer<PEERS>, C, S>;

/// A unit has the slot of its place, which no other is in: a port gives places below its
/// `STAGING`, as many as there are slots.
impl<H, const STAGING: usize> Slotted<STAGING> for UnitHandle<'_, H> {
    fn slot(&self) -> Index<STAGING> {
        Index::residue(self.place().get())
    }
}

impl<'id, H, const STAGING: usize> Unit<STAGING> for UnitHandle<'id, H> {
    type Lendable = Lendable<'id, H>;

    fn lendable(self) -> Result<Lendable<'id, H>, Self> {
        match self {
            Self::Lendable(unit) => Ok(unit),
            last @ Self::Last(_) => Err(last),
        }
    }

    fn lies(&self) -> Lies {
        match self {
            Self::Lendable(_) => Lies::InItsOwn,
            Self::Last(_) => Lies::InTheLast,
        }
    }
}

/// A whole MSDU has the slot of its context, which is lent out with it.
impl Slotted<CONTEXTS> for WholeMsdu<'_> {
    fn slot(&self) -> Index<CONTEXTS> {
        self.number()
    }
}

/// The line of the link that a unit came on, `sender` its peer.
const fn link<const PEERS: usize>(sender: Option<(Peer<PEERS>, Carrying)>) -> Link<Peer<PEERS>> {
    match sender {
        Some((peer, Carrying::Carrying)) => Link::Carrying(peer),
        Some((_, Carrying::Held)) | None => Link::Held,
    }
}

/// The network of a peer, asked for one unit.
struct Of<'n, N, L, const PEERS: usize> {
    network: &'n mut N,
    peer: Peer<PEERS>,
    lent: PhantomData<fn() -> L>,
}

/// How the core asks `network` for a peer's unit.
const fn of<'n, L, N: Receives<L, PEERS>, const PEERS: usize>(
    network: &'n mut N,
) -> impl FnOnce(&Peer<PEERS>) -> Of<'n, N, L, PEERS> {
    |peer| Of {
        network,
        peer: *peer,
        lent: PhantomData,
    }
}

impl<'n, L, N: Receives<L, PEERS>, const PEERS: usize> Takes for Of<'n, N, L, PEERS> {
    type Cell = N::Cell<'n>;
    type Places = N::Places<'n>;

    fn room(&self) -> Room {
        self.network.room(self.peer)
    }

    fn give(self, first: First, most: NonZeroU16) -> Gives<Self::Cell, Self::Places> {
        self.network.give(self.peer, first, most)
    }

    fn places(self, most: NonZeroU16) -> GivesPlaces<Self::Places> {
        self.network.places(self.peer, most)
    }
}

/// The lines of what waits for a network, an interface each.
const LINES: [VifRole; 2] = [VifRole::Station, VifRole::AccessPoint];

/// An open round over the port of a radio of `PEERS` peers, with what a received unit goes
/// up to: the network and the controllers.
pub struct Section<'s, 'p, 'id, P: ReceivePort<'id>, N, C, const PEERS: usize> {
    round: Round<'p, 'id, P>,
    network: &'s mut N,
    told: &'s mut C,
    now: Instant,
    /// The channel that the port stands on.
    on: Channel,
    after: After,
}

/// Whether an intake is owed behind a round.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum After {
    Nothing,
    /// A client that slept listens again and what waited for it goes, a station's silence is over, or a peer is owed a frame of
    /// the engine's own.
    Intake,
}

impl<'s, 'p, 'id, P: DataPlanePort<'id>, N, C, const PEERS: usize>
    Section<'s, 'p, 'id, P, N, C, PEERS>
{
    /// Open a round over `port` at `now`.
    fn open(
        port: &'p mut P,
        network: &'s mut N,
        told: &'s mut C,
        (now, on): (Instant, Channel),
    ) -> Self
    where
        N: Receives<P::Lent, PEERS>,
    {
        Self {
            round: Round::open(port, now),
            network,
            told,
            now,
            on,
            after: After::Nothing,
        }
    }

    /// The unit of `handle` was read, and something of the engine's own is owed for it.
    pub(super) fn read(&mut self, handle: UnitHandle<'id, P::Held>) {
        self.round.release(handle);
        self.after = After::Intake;
    }

    /// What a step of the receive agreements left to answer.
    const fn replies(&mut self, owed: RxReplyOwed) {
        match owed {
            RxReplyOwed::Owed => self.after = After::Intake,
            RxReplyOwed::Nothing => {}
        }
    }

    /// The port's places, `outside` of them taken outside the pressure rule. Those that a
    /// controller's units may still take are nobody else's.
    fn places<const STAGING: usize>(&self, outside: Length<STAGING>) -> Places
    where
        C: Told<'id, P::Lent, P::Meta, PEERS>,
    {
        Places {
            outside: Length::clamped(outside.get()),
            staging: P::STAGING.saturating_sub(self.told.units().home()),
        }
    }

    /// When the section runs.
    pub(super) const fn now(&self) -> Instant {
        self.now
    }

    /// The staged unit of `handle`, as it was received.
    pub(super) fn view<'u>(
        &'u self,
        handle: &'u UnitHandle<'id, P::Held>,
    ) -> Received<'u, P::Meta> {
        self.round.unit(handle)
    }
}

/// The places of the receive half's tables.
pub(super) struct ReceiveRoom<'r, 'id, H, const STAGING: usize> {
    waiting: MaybeUninit<Waiting<'r, 'id, H, STAGING>>,
}

impl<H, const STAGING: usize> ReceiveRoom<'_, '_, H, STAGING> {
    /// Nothing lies in it.
    pub(super) const EMPTY: Self = Self {
        waiting: MaybeUninit::uninit(),
    };
}

/// The receive half's state while the data runs.
pub struct Receive<'r, 'id, H, const STAGING: usize> {
    delivery: Delivery<'r, 'id, H, STAGING>,
}

/// What a decision about a received unit is carried out on.
struct Delivery<'r, 'id, H, const STAGING: usize> {
    /// The pressure rule: what waits for the network, the units it holds.
    pressure: Occupied<'r, Waiting<'r, 'id, H, STAGING>>,
    /// The MSDUs that come in fragments.
    fragments: Fragments<'r>,
    refusals: RxRefusals,
    /// The windows that began at a unit which could not wait behind their holes, saturating.
    windows_moved: u16,
}

impl<'r, 'id: 'r, H, const STAGING: usize> Receive<'r, 'id, H, STAGING> {
    /// Nothing waits, the tables made in `room`.
    pub(super) fn new(
        room: &'r mut ReceiveRoom<'r, 'id, H, STAGING>,
        (late, first): (Duration, Duration),
        fragments: Fragments<'r>,
    ) -> Self {
        let ReceiveRoom { waiting } = room;
        let mut pressure = Occupied::fill(waiting, const { Pressure::new(Duration::ZERO) });
        pressure.waits_for(late, first);
        Self {
            delivery: Delivery {
                pressure,
                fragments,
                refusals: RxRefusals {
                    link_held: 0,
                    no_link: 0,
                    no_place_to_wait: 0,
                    late: 0,
                    foreign: 0,
                    unverified: 0,
                    no_key: 0,
                    earlier_key: 0,
                    replayed: 0,
                    duplicate: 0,
                    own: 0,
                    aggregated_eapol: 0,
                    fragment: 0,
                    undecapsulable: 0,
                    amsdu_addresses: 0,
                    no_agreement: 0,
                    reorder: 0,
                },
                windows_moved: 0,
            },
        }
    }

    /// The link of the peer at `transmitter` with the interface at `receiver` ended, or
    /// its key is removed: what it began in fragments goes on with nothing.
    pub(super) fn forget_fragments(&mut self, receiver: Eui48, transmitter: Eui48) {
        self.delivery.fragments.forget(receiver, transmitter);
    }

    /// A unit that is for no interface: back, counted.
    #[cold]
    #[inline(never)]
    pub(super) fn foreign<P, N, C, const PEERS: usize>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id, H>,
    ) where
        P: DataPlanePort<'id, Held = H>,
    {
        section.round.release(handle);
        self.delivery.refusals.count(RxRefusal::Foreign);
    }

    /// The units waiting for the network, for the crate's search.
    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        self.delivery.pressure.waiting()
    }

    /// The places of the units that wait for the network, in their turn, for the crate's
    /// search.
    #[cfg(test)]
    pub(super) fn waiting_places(
        &self,
    ) -> std::vec::Vec<Index<{ oer_protocols_ieee80211_contracts_lower_mac::PLACES }>> {
        let waiting = self.delivery.pressure.queue().into_iter();
        waiting
            .filter_map(|(kind, _)| match kind {
                Kind::Unit(unit) => Some(unit.place()),
                Kind::Aside(_) => None,
            })
            .collect()
    }

    /// Whether the next round reads the ring.
    pub(super) fn reading(&self) -> Reading {
        self.delivery.pressure.reading()
    }

    /// The refusals counted so far.
    pub(super) const fn refusals(&self) -> RxRefusals {
        self.delivery.refusals
    }

    /// How often a window began at a unit that could not wait behind its holes.
    pub(super) const fn windows_moved(&self) -> u16 {
        self.delivery.windows_moved
    }

    /// The units of which the network got a part before the rest.
    pub(super) fn in_parts(&self) -> UnitsInParts {
        self.delivery.pressure.in_parts()
    }

    /// The receive half's state, for the engine's search: the core's (the
    /// places that wait, the order of their deadlines with their ties, the
    /// agreements' `gap` deadline's place in it, the units lent) and the
    /// refusals.
    #[cfg(test)]
    pub(super) fn key(&self, gaps: &[Option<Instant>]) -> std::string::String {
        std::format!(
            "{}|{:?}",
            self.delivery.pressure.key(gaps, |waiting| match waiting {
                // A unit's place, or a context past them.
                Kind::Unit(unit) => unit.place().to_u8(),
                Kind::Aside(_) => u8::MAX,
            }),
            self.delivery.refusals
        )
    }

    /// When the oldest of what waits for the network is late.
    pub(super) fn bound(&self) -> Option<Instant> {
        self.delivery.pressure.bound()
    }

    /// One round over `port` for the interfaces `parts`.
    pub(super) fn round<P, N, C, S, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        network: &mut N,
        told: &mut C,
        now: Instant,
        (data, parts): (Data, &mut S),
    ) -> Rounded
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES, Held = H>,
        N: Receives<P::Lent, PEERS>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
        S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    {
        network.round_begins();
        let mut section = {
            let on = port.channel();
            Section::open(port, network, told, (now, on))
        };
        self.delivery.pressure.reclaimed(section.round.reclaimed());
        // A client's first data goes in its turn once its link carries.
        while let Some(unit) = self.delivery.pressure.first_data(
            |unit| {
                let view = section.round.unit(unit);
                let sender = view
                    .head
                    .header()
                    .and_then(|header| parts.sender(header.receiver, header.transmitter));
                match sender {
                    Some((_, Carrying::Carrying)) => Stands::Goes,
                    Some((_, Carrying::Held)) => Stands::Waits,
                    None => Stands::Ends,
                }
            },
            now,
        ) {
            section.round.release(unit);
            self.delivery.refusals.count(RxRefusal::LinkHeld);
        }
        self.waits_go(&mut section, parts);
        // Then what the reorder released, in its order.
        parts.ready(self, &mut section);
        self.delivery.pressure.drained();
        let mut staged: usize = 0;
        while self.delivery.pressure.reading() == Reading::Reads
            && let Some(unit) = section.round.staged()
        {
            staged = staged.saturating_add(1);
            // It comes taken, and is released unless it is kept.
            match data {
                Data::Flowing => parts.staged(self, &mut section, unit),
                // Nothing is anyone's while the data does not flow.
                Data::Stopped | Data::Rested => self.foreign(&mut section, unit),
            }
            // What the unit released, itself among them: a round leaves
            // nothing that was released to the next.
            parts.ready(self, &mut section);
            // One past what all windows may retain: the oldest hole waits no more, and at least one unit goes.
            if parts.retained().get() > S::MOST_RETAINED {
                parts.hole_gives_way(now);
                parts.ready(self, &mut section);
            }
        }
        // Behind what this round was given: a hole whose time is over is filled by the frame that
        // just landed, and an agreement that was idle too long by the one that shows it is not.
        // One service is not the ring: a hole's frame that lies deeper, behind more units than
        // the port staged, comes late, and no busy ring holds a hole open for it.
        if data == Data::Flowing {
            parts.tick(&mut section);
        }
        parts.ready(self, &mut section);
        // Every place is lent or retained: none of them has a time of its own, so the oldest hole
        // waits no more, and what was behind it waits for the network or goes.
        let frees = |receive: &Self, parts: &S| {
            let retained = Length::clamped(parts.retained().get());
            receive.delivery.pressure.frees(retained, P::STAGING)
        };
        if frees(self, parts) == Frees::Nobody {
            parts.hole_gives_way(now);
            parts.ready(self, &mut section);
        }
        if frees(self, parts) == Frees::Waiting {
            self.delivery.pressure.ran_out();
        }
        // Behind all that the network had room for: a unit that waits in the last long place gives it to the
        // one that the ring stands for, and with it whatever is behind that, of every interface.
        if section.round.stands().is_raised() {
            self.gives_way(&mut section, parts);
            // What waited behind it may go now.
            self.waits_go(&mut section, parts);
        }
        let after = section.after;
        // What the ring holds yet is the port's to say: its receive fact stands.
        let ring = match section.round.close() {
            PortRest::Round => Ring::Holds,
            PortRest::Signal => Ring::Empty,
        };
        let rest = match after {
            After::Nothing => Rest::Event,
            After::Intake => Rest::Round,
        };
        Rounded { rest, staged, ring }
    }

    /// What waits for the network goes, as far as that has room.
    fn waits_go<P, N, C, S, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        parts: &mut S,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES, Held = H>,
        N: Receives<P::Lent, PEERS>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
        S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    {
        // Each interface's from its head, as the core decides with
        // what the round reads of each: until the head still waits.
        for line in LINES {
            let own = parts.own().of(line).map(IndividualAddress::get);
            loop {
                let Section {
                    round,
                    network,
                    now,
                    ..
                } = &mut *section;
                let decision = self.delivery.pressure.next(
                    line,
                    |unit| {
                        let view = round.unit(unit);
                        let sender = view
                            .head
                            .header()
                            .and_then(|header| parts.sender(header.receiver, header.transmitter));
                        (need_of(&view, own), link(sender))
                    },
                    |msdu| {
                        let lane = msdu.lane();
                        link(parts.sender(lane.receiver, lane.transmitter))
                    },
                    of(&mut **network),
                    *now,
                );
                if matches!(decision, Decision::Kept) {
                    break;
                }
                self.delivery.carry(round, decision);
            }
        }
    }

    /// The ring stands for a long place: a unit that waits in the last one goes back at this round's close,
    /// what is left of it refused. One is enough, and there is one at the most.
    #[cold]
    fn gives_way<P, N, C, S, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        parts: &mut S,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES, Held = H>,
        N: Receives<P::Lent, PEERS>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
        S: Parts<'id, P, PEERS, BYTES, FRAMES, STAGING>,
    {
        for line in LINES {
            let own = parts.own().of(line).map(IndividualAddress::get);
            let decision: Decided<'_, '_, _, TakesNone, TakesNone, PEERS> =
                self.delivery.pressure.gives_way(line, |unit| {
                    match need_of(&section.round.unit(unit), own) {
                        Need::Data(_, count) => count,
                        // Its bytes stay as they were offered.
                        Need::Unread(_) => 1,
                    }
                });
            if !matches!(decision, Decision::Kept) {
                self.delivery
                    .carry::<P, _, _, PEERS>(&mut section.round, decision);
                return;
            }
        }
    }

    /// Take the staged unit of `handle`, which is for the interface of `links`; the others'
    /// agreements retain `others`. Whether it is kept in the last place.
    pub(super) fn staged<
        P,
        N,
        C,
        I,
        K,
        Pace: RateControl,
        const PEERS: usize,
        const COUNT: usize,
        const GROUPS: usize,
        const BANKS: usize,
        const WINDOW: usize,
    >(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        links: Links<'_, '_, 'id, I, Pace, K, H, COUNT, GROUPS, BANKS, STAGING, WINDOW>,
        others: Length<STAGING>,
        (handle, readers): (UnitHandle<'id, H>, Readers),
    ) where
        P: DataPlanePort<'id, Caps = K, Held = H>,
        N: Receives<P::Lent, PEERS>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
        I: InterfaceRole,
        K: Ieee80211Capabilities,
    {
        let Links {
            mut senders,
            agreements,
        } = links;
        let now = section.now;
        let view = section.round.unit(&handle);
        match senders.heard(&view, section.on, now) {
            Some(Hears::Goes) => section.after = After::Intake,
            Some(Hears::Stranger(address)) => {
                let units = section.told.units_mut();
                if let Some(ticket) = units.take(Class::Lost, address.get(), I::ROLE) {
                    section.told.stranger(Stranger::new(address, ticket));
                }
            }
            None => {}
        }
        let stay = match &handle {
            UnitHandle::Lendable(_) => Stay::Allowed,
            UnitHandle::Last(_) => Stay::Never,
        };
        // Looked up once: a frame that goes straight up takes its sender along.
        let asked = match view.head {
            RxHead::Frame(_) | RxHead::Keyless(_) => None,
            RxHead::Control(_) => window(&view, &mut senders),
        };
        let named = (senders.bss, senders.at.own());
        let mut sender = view
            .head
            .header()
            .and_then(|header| senders.of(header.receiver, header.transmitter));
        let route = match view.head {
            RxHead::Frame(header) => route((&view, header), stay, sender.as_mut(), named, now),
            RxHead::Control(_) => asked.map_or(Route::Back, |(lane, sequence)| {
                Route::Window(lane, sequence)
            }),
            // Heard above; there is nothing of it to read.
            RxHead::Keyless(_) => Route::Back,
        };
        // One place for every link: a protected one's repeats are refused before the agreement.
        if let Some(lane) = route.lane() {
            agreements.heard(now, lane);
        }
        let unknown = route
            .uses_agreement(&view)
            .filter(|lane| !agreements.orders(*lane));
        if let Some(lane) = unknown {
            let owed = agreements.not_agreed(lane);
            section.replies(owed);
        }
        let view = section.round.unit(&handle);
        match route {
            Route::Back => {}
            Route::Controller(peer, class) => {
                let of = peer.map_or(FrameOf::Stranger(readers), |peer: PeerOf<I, COUNT>| {
                    FrameOf::Peer(peer.peer::<PEERS>())
                });
                self.delivery.up(section, (of, class), I::ROLE, handle);
                return;
            }
            Route::Refuse(reason) | Route::Repeats(_, reason) => {
                self.delivery.refusals.count(reason);
            }
            Route::Unheard(class) => section.told.units_mut().dropped(class),
            Route::Agreements(from, action) => offer(section, agreements, &from, action),
            Route::Fragment(sender) => {
                // Read here and copied: the unit goes back at the round's close.
                let from = (sender.from.peer.peer::<PEERS>(), sender.from.carrying);
                let peer = sender.from.peer.index();
                let ordered = |tid| agreements.orders(RxLane { peer, tid });
                match joined(&view, sender, ordered, now, &mut self.delivery.fragments) {
                    Ok(None) => {}
                    Ok(Some(msdu)) => {
                        let asks = of(&mut *section.network);
                        let line = (I::ROLE, link(Some(from)));
                        let decision = self.delivery.pressure.offer_aside(msdu, line, asks, now);
                        self.delivery.carry(&mut section.round, decision);
                    }
                    Err(reason) => self.delivery.refusals.count(reason),
                }
            }
            // Read here: the request goes back at the round's close.
            Route::Window(lane, sequence) => {
                agreements.block_ack_request(now, lane, sequence, &mut ());
            }
            Route::Data(..) if unknown.is_some() => {
                self.delivery.refusals.count(RxRefusal::NoAgreement);
            }
            Route::Data(sender, ordered, carries) => {
                // The places taken outside the core before the frame
                // joins.
                let outside = both(others, agreements.retained());
                let disposition = match ordered {
                    Some(arrival) => {
                        let port = section.round.link();
                        agreements.receive(port, now, arrival, handle, &mut ())
                    }
                    None => RxDisposition::Deliver(handle),
                };
                match disposition {
                    // The unit that was given: what the reorder let go is popped ([`Self::ready`]).
                    RxDisposition::Deliver(handle) => {
                        self.next_in_order(section, sender, (handle, carries), outside);
                    }
                    RxDisposition::Retained | RxDisposition::Released => {}
                    RxDisposition::PastHoles => {
                        let moved = &mut self.delivery.windows_moved;
                        *moved = moved.saturating_add(1);
                    }
                    RxDisposition::Recycle(handle) => {
                        section.round.release(handle);
                        self.delivery.refusals.count(RxRefusal::Reorder);
                    }
                }
                return;
            }
        }
        section.round.release(handle);
    }

    /// The data of the interface of `links` stops, its links ended: what its agreements
    /// retain and what of it waits for the network goes back undelivered, in a round of its
    /// own that reads nothing of the ring. The hardware's agreements end with the radio.
    pub(super) fn stop<
        P,
        I,
        K,
        Pace: RateControl,
        const COUNT: usize,
        const GROUPS: usize,
        const BANKS: usize,
        const WINDOW: usize,
    >(
        &mut self,
        port: &mut P,
        links: Links<'_, '_, 'id, I, Pace, K, H, COUNT, GROUPS, BANKS, STAGING, WINDOW>,
        now: Instant,
    ) where
        P: DataPlanePort<'id, Caps = K, Held = H>,
        I: InterfaceRole,
        K: Ieee80211Capabilities,
    {
        let Links { agreements, .. } = links;
        let mut round = Round::open(port, now);
        self.delivery.pressure.reclaimed(round.reclaimed());
        for handle in agreements.held() {
            round.release(handle);
        }
        while let Some(waiter) = self.delivery.pressure.withdraw(I::ROLE) {
            self.delivery.give_back(&mut round, waiter);
        }
        let _: PortRest = round.close();
    }

    /// End the receive agreements of `peer`, each through `port` at once, in
    /// a round of its own: what they retained goes back undelivered, each counted for `reason`,
    /// for our MAC acknowledged it and it is lost to the peer. The
    /// ring is left to the caller's next round.
    pub(super) fn end_agreements<
        P,
        I,
        K,
        const COUNT: usize,
        const BANKS: usize,
        const WINDOW: usize,
    >(
        &mut self,
        port: &mut P,
        agreements: &mut Agreements<'r, 'id, I, K, H, COUNT, BANKS, STAGING, WINDOW>,
        (peer, named, reason): (PeerOf<I, COUNT>, u8, RxRefusal),
        now: Instant,
    ) where
        P: DataPlanePort<'id, Caps = K, Held = H>,
        I: InterfaceRole,
        K: Ieee80211Capabilities,
    {
        let mut round = Round::open(port, now);
        self.delivery.pressure.reclaimed(round.reclaimed());
        agreements.end(peer.index(), round.link(), &mut ());
        // Every round delivers what was released in it: these are the
        // ended agreements' alone.
        while let Some(handle) = agreements.pop_ready() {
            round.release(handle);
            self.delivery.refusals.count(reason);
        }
        while I::ROLE == VifRole::AccessPoint
            && let Some(unit) = self.delivery.pressure.first_data_of(named)
        {
            round.release(unit);
            self.delivery.refusals.count(reason);
        }
        let _: PortRest = round.close();
    }

    /// Deliver what the reorder of `links` released in a round of its own, which reads
    /// nothing of the ring; the other interfaces' agreements retain `others`.
    pub(super) fn deliver_released<
        P,
        N,
        C,
        I,
        K,
        Pace: RateControl,
        const PEERS: usize,
        const COUNT: usize,
        const GROUPS: usize,
        const BANKS: usize,
        const WINDOW: usize,
    >(
        &mut self,
        port: &mut P,
        links: Links<'_, '_, 'id, I, Pace, K, H, COUNT, GROUPS, BANKS, STAGING, WINDOW>,
        others: Length<STAGING>,
        network: &mut N,
        told: &mut C,
        now: Instant,
    ) where
        P: DataPlanePort<'id, Caps = K, Held = H> + PortRates<'id>,
        N: Receives<P::Lent, PEERS>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
        I: InterfaceRole,
        K: Ieee80211Capabilities,
    {
        let mut section = {
            let on = port.channel();
            Section::<_, _, _, PEERS>::open(port, network, told, (now, on))
        };
        self.delivery.pressure.reclaimed(section.round.reclaimed());
        self.ready(&mut section, links, others);
        let _: PortRest = section.round.close();
    }

    /// Deliver what the reorder of `links` released, in its order, behind what waits;
    /// a held link's is refused. The other interfaces' agreements retain `others`.
    pub(super) fn ready<
        P,
        N,
        C,
        I,
        K,
        Pace: RateControl,
        const PEERS: usize,
        const COUNT: usize,
        const GROUPS: usize,
        const BANKS: usize,
        const WINDOW: usize,
    >(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        links: Links<'_, '_, 'id, I, Pace, K, H, COUNT, GROUPS, BANKS, STAGING, WINDOW>,
        others: Length<STAGING>,
    ) where
        P: DataPlanePort<'id, Held = H>,
        N: Receives<P::Lent, PEERS>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
        I: InterfaceRole,
        K: Ieee80211Capabilities,
    {
        let Links {
            mut senders,
            agreements,
        } = links;
        let mut next = agreements.pop_ready();
        while let Some(handle) = next {
            let header = section.round.unit(&handle).head.header();
            // It is from an agreement, whose peer is linked: a link's end takes back what its
            // agreements retained before the link goes (`LinkedPeer::unlink`), and no
            // round leaves a released unit to the next. So the sender is there; no type
            // says it, since the link lies in the engine's table and the unit waits
            // between rounds. Without one the frame goes no further: only what `accept`
            // took is offered.
            let sender = header.and_then(|header| senders.of(header.receiver, header.transmitter));
            let Some(mut sender) = sender else {
                section.round.release(handle);
                self.delivery.refusals.count(RxRefusal::NoLink);
                next = agreements.pop_ready();
                continue;
            };
            // What one arrival lets go is of one agreement, so of one sender: looked up once for the run.
            let mut of_it = handle;
            next = loop {
                let outside = both(others, agreements.retained());
                // What its arrival read of it did not wait with it.
                let view = section.round.unit(&of_it);
                let carries = match view.head {
                    RxHead::Frame(header) => Carries::of(header, view.bytes),
                    RxHead::Control(_) | RxHead::Keyless(_) => Carries::Unread,
                };
                self.next_in_order(section, &mut sender, (of_it, carries), outside);
                let Some(unit) = agreements.pop_ready() else {
                    break None;
                };
                let header = section.round.unit(&unit).head.header();
                if !header.is_some_and(|header| sender.sent(header)) {
                    break Some(unit);
                }
                of_it = unit;
            };
        }
    }

    /// A unit of `sender` that is next in order, and what it carries: its packet number and its
    /// Sequence Control are taken, or it is refused; then EAPOL goes to the
    /// controller, read in place and back; data is offered to the pressure
    /// rule with its need and link, and what it decides carried out.
    ///
    /// The packet number is read here, before a delivery writes Ethernet
    /// addresses over its header; what waits for the network was checked.
    fn next_in_order<P, N, C, I, const PEERS: usize, const COUNT: usize, const GROUPS: usize>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        sender: &mut Sender<'_, '_, 'id, I, COUNT, GROUPS>,
        (handle, carries): (UnitHandle<'id, H>, Carries),
        outside: Length<STAGING>,
    ) where
        P: DataPlanePort<'id, Held = H>,
        N: Receives<P::Lent, PEERS>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
        I: InterfaceRole,
    {
        let view = section.round.unit(&handle);
        match accept(&view, sender, section.now) {
            Ok(Some(KeyName::Group(key_id))) => {
                sender.group_heard(key_id, section.round.link());
            }
            Ok(under) => {
                match sender.is_here(under) {
                    AsksAgain::Yes => section.after = After::Intake,
                    AsksAgain::No => {}
                }
                match sender.opens(under, section.now) {
                    Opens::Yes => section.after = After::Intake,
                    Opens::No => {}
                }
            }
            Err(reason) => {
                section.round.release(handle);
                self.delivery.refusals.count(reason);
                return;
            }
        }
        if carries.eapol() {
            sender.eapol_came(section.now);
            let of = FrameOf::Peer(sender.from.peer.peer::<PEERS>());
            let class = match sender.from.protection {
                LinkProtection::Ccmp => Class::Proven,
                LinkProtection::Open => Class::Open,
            };
            self.delivery.up(section, (of, class), I::ROLE, handle);
            return;
        }
        let from = (sender.from.peer.peer::<PEERS>(), sender.from.carrying);
        let link = match sender.from.held {
            HeldData::Kept(since) => Link::First(sender.from.peer.peer::<PEERS>().to_u8(), since),
            HeldData::Refused | HeldData::Opens => link(Some(from)),
        };
        let places = section.places(outside);
        let need = need(&section.round.unit(&handle), Some(sender.from.own), carries);
        let asks = of(&mut *section.network);
        let decision =
            self.delivery
                .pressure
                .offer(handle, I::ROLE, (need, link, asks), places, section.now);
        self.delivery.carry(&mut section.round, decision);
    }
}

impl<'r, 'id: 'r, H, const STAGING: usize> Delivery<'r, 'id, H, STAGING> {
    /// Lend a frame to the controller, when it has a ticket: else it is dropped, and counted. It is lent
    /// either kind: it gives back what it read at once, and its tickets bound how many it has.
    #[cold]
    #[inline(never)]
    fn up<P, N, C, const PEERS: usize>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        (of, class): (FrameOf<PEERS>, Class),
        role: VifRole,
        handle: UnitHandle<'id, H>,
    ) where
        P: DataPlanePort<'id, Held = H>,
        C: Told<'id, P::Lent, P::Meta, PEERS>,
    {
        let Section { round, told, .. } = section;
        let Received { head, meta, .. } = round.unit(&handle);
        // It has left the place's table when it is read: the header and the evidence go with it.
        let what = (*head, *meta);
        let from = head.header().map(|header| header.transmitter);
        let ticket = from.and_then(|from| told.units_mut().take(class, from, role));
        let Some(ticket) = ticket else {
            round.release(handle);
            return;
        };
        self.pressure.lends();
        let unit = round.lend_to_controller(handle);
        told.heard(Heard::new((of, class), what, unit, ticket));
    }

    /// Carry out what the core decided, in the open `round`. What the network gave is in the decision, and is the way
    /// to it.
    fn carry<P, C, S, const PEERS: usize>(
        &mut self,
        round: &mut Round<'_, 'id, P>,
        decision: Decided<'r, 'id, H, C, S, PEERS>,
    ) where
        P: DataPlanePort<'id, Held = H>,
        C: LendsUnit<P::Lent, PEERS>,
        S: CopiesFrames,
    {
        match decision {
            Decision::Kept => {}
            Decision::Refused(waiter, reason, msdus) => {
                self.give_back(round, waiter);
                self.refusals.count_each(reason, msdus);
            }
            Decision::CopyAside(msdu, mut places) => {
                places.copy(msdu.msdu());
                self.fragments.free(msdu);
            }
            Decision::Lend(handle, msdus, cell, peer) => {
                let unit = round.lend(handle);
                cell.lend(LentData::new(peer, msdus, unit));
            }
            Decision::Copy(handle, msdus, part) => {
                let Part { skip, places, then } = part;
                copy(round.unit(&handle), msdus, skip, places);
                match then {
                    Then::Back => round.release(handle),
                    // What was given was less than was asked for, so the network raises for the rest.
                    Then::Waits(on) => self.pressure.goes_on(handle, on),
                }
            }
        }
    }

    /// What waited goes back undelivered: a unit to the ring at the round's
    /// close, an MSDU's context to the next.
    fn give_back<P>(
        &mut self,
        round: &mut Round<'_, 'id, P>,
        waiter: Kind<UnitHandle<'id, H>, WholeMsdu<'r>>,
    ) where
        P: DataPlanePort<'id, Held = H>,
    {
        match waiter {
            Kind::Unit(handle) => round.release(handle),
            Kind::Aside(msdu) => self.fragments.free(msdu),
        }
    }
}

/// Copy the MSDUs of the taken unit `unit` behind the first `skip` into the network's `places`, as many as they are.
fn copy<M>(unit: Received<'_, M>, msdus: Msdus, skip: u16, mut places: impl CopiesFrames) {
    let count = places.count();
    let next = msdus.each(unit.bytes).skip(usize::from(skip));
    for msdu in next.take(usize::from(count)) {
        places.copy(msdu);
    }
}

/// What the unit of `view`, which `carries` that, needs of the network. `own` is the
/// address of the interface that it is for.
fn need<M>(view: &Received<'_, M>, own: Option<Eui48>, carries: Carries) -> Need<Msdus> {
    let RxHead::Frame(header) = view.head else {
        return Need::Unread(RxRefusal::Undecapsulable);
    };
    match msdus((header, view.bytes), own, carries) {
        Ok(msdus) => Need::Data(msdus, msdus.count()),
        Err(reason) => Need::Unread(reason),
    }
}

/// The same of a unit that waited for the network, read anew.
fn need_of<M>(view: &Received<'_, M>, own: Option<Eui48>) -> Need<Msdus> {
    let carries = match view.head {
        RxHead::Frame(header) => Carries::of(header, view.bytes),
        RxHead::Control(_) | RxHead::Keyless(_) => Carries::Unread,
    };
    need(view, own, carries)
}

/// The places two reorders' frames take, each frame in one of its own.
pub(super) fn both<const STAGING: usize>(
    first: Length<STAGING>,
    second: Length<STAGING>,
) -> Length<STAGING> {
    Length::clamped(first.get().saturating_add(second.get()))
}

/// Where a staged unit goes.
enum Route<'a, 's, 'r, 'id, I, const COUNT: usize, const GROUPS: usize> {
    /// Back to the ring at the round's close: a control frame nobody reads, a
    /// frame of no link of ours, a Null, one whose key the port lacks.
    Back,
    /// Lent to the controller, when it has a ticket for one of the class.
    Controller(Option<PeerOf<I, COUNT>>, Class),
    /// Taken for the network, or EAPOL for the controller: it takes its
    /// number in the window of the agreement that orders it first, and goes
    /// on when the reorder releases it (at once without an agreement).
    Data(
        &'a mut Sender<'s, 'r, 'id, I, COUNT, GROUPS>,
        Option<RxArrival<COUNT>>,
        Carries,
    ),
    /// A fragment of an MSDU of the linked peer: copied into its context.
    Fragment(&'a mut Sender<'s, 'r, 'id, I, COUNT, GROUPS>),
    /// A BlockAckReq of the linked peer: the agreement's window moves to the
    /// number.
    Window(RxLane<COUNT>, SequenceNumber),
    /// A Block Ack Action of a receive agreement that a linked peer sent: the agreements take
    /// it.
    Agreements(RxPeer<I, COUNT>, BlockAckAction),
    /// A frame for the controller that is none of a peer's: dropped, counted by its class.
    Unheard(Class),
    /// Refused, counted, back.
    Refuse(RxRefusal),
    /// The same of a repeat of what the linked peer sent, in the lane of the agreement that would
    /// order it.
    Repeats(Option<RxLane<COUNT>>, RxRefusal),
}

impl<I, const COUNT: usize, const GROUPS: usize> Route<'_, '_, '_, '_, I, COUNT, GROUPS> {
    /// The lane of the agreement that the unit is of, when there is one.
    fn lane(&self) -> Option<RxLane<COUNT>> {
        match self {
            Self::Data(_, arrival, _) => arrival.as_ref().map(|arrival| arrival.lane),
            Self::Window(lane, _) => Some(*lane),
            Self::Repeats(lane, _) => *lane,
            Self::Back
            | Self::Controller(..)
            | Self::Fragment(_)
            | Self::Agreements(..)
            | Self::Unheard(_)
            | Self::Refuse(_) => None,
        }
    }

    /// The lane whose agreement `view`, which goes this way, takes for granted: a BlockAckReq does,
    /// and data that asks for a BlockAck alone.
    fn uses_agreement<M>(&self, view: &Received<'_, M>) -> Option<RxLane<COUNT>> {
        match self {
            Self::Window(lane, _) => Some(*lane),
            Self::Data(_, Some(arrival), _) => {
                let qos = view.head.header()?.qos?;
                qos.is_under_block_ack().then_some(arrival.lane)
            }
            Self::Data(_, None, _)
            | Self::Back
            | Self::Controller(..)
            | Self::Fragment(_)
            | Self::Agreements(..)
            | Self::Unheard(_)
            | Self::Refuse(_)
            | Self::Repeats(..) => None,
        }
    }
}

/// Whether `action` is of an agreement this end receives under: the peer
/// asks for it as its originator, or ends it so. An ADDBA Response and a
/// recipient's DELBA are of a transmit agreement, which the controller
/// negotiates.
const fn receives(action: BlockAckAction) -> bool {
    match action {
        BlockAckAction::AddbaRequest { .. }
        | BlockAckAction::Delba {
            initiator: DelbaInitiator::Originator,
            ..
        } => true,
        BlockAckAction::AddbaResponse { .. }
        | BlockAckAction::Delba {
            initiator: DelbaInitiator::Recipient,
            ..
        } => false,
    }
}

/// Offer `action` of the linked peer `from` to its receive agreements, in
/// `section`: a request is always answered.
#[cold]
#[inline(never)]
fn offer<
    'id,
    P,
    N,
    C,
    I,
    K,
    const PEERS: usize,
    const COUNT: usize,
    const BANKS: usize,
    const STAGING: usize,
    const WINDOW: usize,
>(
    section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    agreements: &mut Agreements<'_, 'id, I, K, P::Held, COUNT, BANKS, STAGING, WINDOW>,
    from: &RxPeer<I, COUNT>,
    action: BlockAckAction,
) where
    P: DataPlanePort<'id, Caps = K>,
    C: Told<'id, P::Lent, P::Meta, PEERS>,
    I: InterfaceRole,
    K: Ieee80211Capabilities,
{
    let offer = RxOffer {
        peer: from.peer.index(),
        address: from.address,
        agreements: from.agreements,
    };
    let owed = agreements.offer(section.round.link(), section.now, offer, action, &mut ());
    section.replies(owed);
}

/// The agreement a BlockAckReq of a linked peer to this interface names, and
/// the number it moves the window to.
#[cold]
#[inline(never)]
fn window<M, K, I, Pace: RateControl, const COUNT: usize, const GROUPS: usize>(
    view: &Received<'_, M>,
    senders: &mut Senders<'_, '_, '_, K, I, Pace, COUNT, GROUPS>,
) -> Option<(RxLane<COUNT>, SequenceNumber)>
where
    K: Ieee80211Capabilities,
    I: InterfaceRole,
{
    let request = parse_compressed_block_ack_request(view.bytes)?;
    let from = senders
        .of(request.receiver, request.transmitter)
        .map(|sender| sender.from)
        .filter(|from| request.receiver == from.own)?;
    let lane = RxLane {
        peer: from.peer.index(),
        tid: request.tid,
    };
    Some((lane, request.starting_sequence))
}

/// The lane of the agreement that a data frame of `peer` is of: an individually addressed QoS
/// frame's.
fn agreement_lane<I: InterfaceRole, const COUNT: usize>(
    header: &RxHeader,
    peer: PeerOf<I, COUNT>,
) -> Option<RxLane<COUNT>> {
    let tid = header.qos.filter(|_| individual(header))?.tid();
    Some(RxLane {
        peer: peer.index(),
        tid,
    })
}

/// How a whole data frame of `peer`, of `age`, arrives at the agreement that
/// would order it: an individually addressed QoS frame's (IEEE Std
/// 802.11-2024, 10.25.6).
fn ordered<M: RxMetadata, I: InterfaceRole, const COUNT: usize>(
    view: &Received<'_, M>,
    header: &RxHeader,
    peer: PeerOf<I, COUNT>,
    (age, stay): (Age, Stay),
) -> Option<RxArrival<COUNT>> {
    Some(RxArrival {
        lane: agreement_lane(header, peer)?,
        arrival: Arrival {
            sequence: SequenceNumber::from_sequence_control(header.sequence_control),
            age,
            carried: carried(view.meta.common()),
        },
        stay,
    })
}

/// How a frame came. A port that does not say is taken to have given a frame
/// of an aggregate: the narrower reading, after which an unnumbered frame
/// moves no window.
const fn carried(meta: &RxMeta) -> Carried {
    let he = matches!(
        meta.rate,
        RxEvidence::HardwareObserved(PhyRate::He(_))
            | RxEvidence::ProtocolValidated(PhyRate::He(_))
    );
    match meta.aggregation {
        RxEvidence::HardwareObserved(Aggregation::Single)
        | RxEvidence::ProtocolValidated(Aggregation::Single) => Carried::Alone,
        _ if he => Carried::HeAggregate,
        _ => Carried::Aggregate,
    }
}

/// The route of a staged unit. Of data it takes nothing: a frame's packet number
/// and Sequence Control are taken as it leaves the reorder ([`accept`]). A management frame waits
/// for none, and its number is taken here.
fn route<'a, 's, 'r, 'id, M: RxMetadata, I, const COUNT: usize, const GROUPS: usize>(
    (view, header): (&Received<'_, M>, &RxHeader),
    stay: Stay,
    sender: Option<&'a mut Sender<'s, 'r, 'id, I, COUNT, GROUPS>>,
    (bss, own): (Option<&NamedBss>, Eui48),
    now: Instant,
) -> Route<'a, 's, 'r, 'id, I, COUNT, GROUPS>
where
    I: InterfaceRole,
{
    if header.control.is_management_frame() {
        return management(view, header, now, bss, sender);
    }
    let Some(sender) = sender.filter(|_| header.control.is_data()) else {
        return if I::ROLE == VifRole::Station && joins(view, header, bss, own) {
            Route::Controller(None, Class::Handshake)
        } else {
            Route::Back
        };
    };
    let from = sender.from;
    // A Null, and a subtype that has no LLC/SNAP behind its header.
    if !header.control.carries_msdu() {
        return Route::Back;
    }
    let protected = header.control.protected();
    // Before any number of it is looked at: it moves no counter, no window and no
    // filter.
    if protected && let Err(reason) = verified(view.meta.common().crypto) {
        return Route::Refuse(reason);
    }
    let carries = Carries::of(header, view.bytes);
    let eapol = carries.eapol();
    if !protected && from.protection == LinkProtection::Ccmp {
        // Anybody can have sent it: EAPOL is the controller's to judge, and
        // reaches it beside the window and the filter, which it would move.
        return match (eapol, I::ROLE, from.carrying) {
            (false, ..) => Route::Refuse(RxRefusal::Unverified),
            // Of a client whose data goes under its key none comes in the open.
            (true, VifRole::AccessPoint, Carrying::Carrying) => Route::Unheard(Class::Open),
            // A Message 3 again, of the first handshake, comes so to a station that has its key.
            (true, VifRole::Station, _) | (true, _, Carrying::Held) => {
                sender.eapol_came(now);
                Route::Controller(Some(from.peer), Class::Handshake)
            }
        };
    }
    let passes = match from.held {
        HeldData::Refused => false,
        HeldData::Kept(_) => !fragment(header),
        // One to a group is under a key that every client has.
        HeldData::Opens => !fragment(header) && individual(header),
    };
    if from.carrying == Carrying::Held && !eapol && !passes {
        return Route::Refuse(RxRefusal::LinkHeld);
    }
    if returned(header, from.own) {
        return Route::Refuse(RxRefusal::Own);
    }
    match look(view, header, sender) {
        Ok(_) if fragment(header) => Route::Fragment(sender),
        Ok(age) => {
            let arrival = ordered(view, header, from.peer, (age, stay));
            Route::Data(sender, arrival, carries)
        }
        Err(reason @ (RxRefusal::Duplicate | RxRefusal::Replayed)) => {
            Route::Repeats(agreement_lane(header, from.peer), reason)
        }
        Err(reason) => Route::Refuse(reason),
    }
}

/// Whether a frame without a link is the first message of the access point that the station joins,
/// which may say it before the station made the link. Anybody can have sent it, and it is the station's to
/// judge. Its place is a handshake's, as behind the link: the Association Response comes just before it, and a
/// farewell of the old link before that.
#[cold]
#[inline(never)]
fn joins<M>(view: &Received<'_, M>, header: &RxHeader, bss: Option<&NamedBss>, own: Eui48) -> bool {
    bss.is_some_and(|bss| bss.bssid().get() == header.transmitter)
        && header.receiver == own
        && header.control.carries_msdu()
        && !header.control.protected()
        && !fragment(header)
        && Carries::of(header, view.bytes).eapol()
}

/// The route of a management frame of `sender`, when it is a linked peer's.
///
/// A protected one is taken once: the port says that it was verified, and its number is above
/// every one taken of the peer's. What is of a receive agreement is read here; an open Action on
/// a link that protects its management frames proves nothing, and is the controller's to judge.
#[cold]
#[inline(never)]
fn management<'a, 's, 'r, 'id, M: RxMetadata, I, const COUNT: usize, const GROUPS: usize>(
    view: &Received<'_, M>,
    header: &RxHeader,
    now: Instant,
    bss: Option<&NamedBss>,
    sender: Option<&'a mut Sender<'s, 'r, 'id, I, COUNT, GROUPS>>,
) -> Route<'a, 's, 'r, 'id, I, COUNT, GROUPS>
where
    I: InterfaceRole,
{
    let beacon = header.control.management_subtype()
        == oer_protocols_ieee80211_wire::frame::ManagementSubtype::Beacon;
    let open = if beacon { Class::Beacon } else { Class::Open };
    let Some(sender) = sender else {
        // The beacons of a network in a set of BSSIDs come from another address than its access point's, which is no
        // peer's (IEEE Std 802.11-2024, 11.1.3.8).
        let ours = bss.is_some_and(|bss| {
            let sends = if beacon { bss.told_by() } else { bss.bssid() };
            sends.get() == header.transmitter
        });
        return Route::Controller(None, if ours { open } else { Class::Stranger });
    };
    let from = sender.from;
    let genuine = match numbered(view, header) {
        Ok(None) => from.management == FrameProtection::Unprotected,
        // To a group it is protected by its MIC element, and is never encrypted.
        Ok(Some(_)) if !individual(header) => return Route::Refuse(RxRefusal::Undecapsulable),
        Ok(Some(numbered)) => {
            let taken = verified(view.meta.common().crypto).and_then(|()| {
                sender
                    .management()
                    .ok_or(RxRefusal::NoKey)?
                    .commit_immediate(numbered.number)
                    .map_err(|_| RxRefusal::Replayed)
            });
            if let Err(reason) = taken {
                return Route::Refuse(reason);
            }
            *sender.verified = now;
            true
        }
        Err(reason) => return Route::Refuse(reason),
    };
    if genuine
        && individual(header)
        && !fragment(header)
        && header.control.management_subtype()
            == oer_protocols_ieee80211_wire::frame::ManagementSubtype::Action
        && let Some(action) = payload_of(header, view.bytes).and_then(parse_block_ack_action)
        && receives(action)
    {
        return Route::Agreements(from, action);
    }
    let class = if header.control.protected() {
        Class::Proven
    } else {
        open
    };
    Route::Controller(Some(from.peer), class)
}

/// Whether a frame is a part of its MSDU: more follow, or it is not the
/// first.
const fn fragment(header: &RxHeader) -> bool {
    header.control.more_fragments() || header.sequence_control.fragment().get() != 0
}

/// Take a fragment of `sender`, which passed the look, and join it to its
/// MSDU: the MSDU when this was its last. Only an individually addressed
/// MSDU comes in fragments, and no A-MSDU does (IEEE Std 802.11-2024, 10.4
/// and 10.11); a TID that an agreement orders (`ordered`) has none.
#[cold]
#[inline(never)]
fn joined<'m, M, I: InterfaceRole, const COUNT: usize, const GROUPS: usize>(
    view: &Received<'_, M>,
    sender: &mut Sender<'_, '_, '_, I, COUNT, GROUPS>,
    ordered: impl FnOnce(Tid) -> bool,
    now: Instant,
    fragments: &mut Fragments<'m>,
) -> Result<Option<WholeMsdu<'m>>, RxRefusal> {
    let header = view.head.header().ok_or(RxRefusal::Fragment)?;
    let tid = header.qos.map(|qos| qos.tid());
    if !individual(header) || header.qos.is_some_and(|qos| qos.amsdu()) || tid.is_some_and(ordered)
    {
        return Err(RxRefusal::Fragment);
    }
    let number = numbered(view, header)?.map(|numbered| numbered.number);
    // An individually addressed frame, so under no group's key.
    let _: Option<KeyName> = accept(view, sender, now)?;
    let part = payload_of(header, view.bytes).ok_or(RxRefusal::Fragment)?;
    let (destination, source) = match role_of(header) {
        DataInterfaceRole::Station => (header.receiver, header.address3),
        DataInterfaceRole::AccessPoint => (header.address3, header.transmitter),
    };
    let fragment = Fragment {
        lane: Lane {
            receiver: header.receiver,
            transmitter: header.transmitter,
            tid,
        },
        destination,
        source,
        sequence: header.sequence_control,
        more: if header.control.more_fragments() {
            MoreFragments::Follow
        } else {
            MoreFragments::Last
        },
        number,
        part,
    };
    match fragments.join(&fragment, now) {
        Ok(Joined::Begun) => Ok(None),
        // EAPOL is the controller's, which reads whole frames of the ring.
        Ok(Joined::Whole(msdu)) if msdu.msdu().ether_type == EtherType::EAPOL => {
            fragments.free(msdu);
            Err(RxRefusal::Fragment)
        }
        Ok(Joined::Whole(msdu)) => Ok(Some(msdu)),
        Err(_) => Err(RxRefusal::Fragment),
    }
}

/// Whether a data frame is this interface's own group frame, which its
/// access point sent to the whole BSS, the interface with it (IEEE Std
/// 802.11-2024, 10.3.6). An A-MSDU's Address 3 names no source.
fn returned(header: &RxHeader, own: Eui48) -> bool {
    header.control.ds() == 2
        && !individual(header)
        && header.address3 == own
        && !header.qos.is_some_and(|qos| qos.amsdu())
}

/// Whether a frame is addressed to one station.
const fn individual(header: &RxHeader) -> bool {
    IndividualAddress::new(header.receiver).is_some()
}

/// What a protected frame counts in: its lane and its packet number.
struct Numbered {
    under: KeyName,
    lane: Tid,
    number: CcmpPacketNumber,
}

/// What a data frame counts in under the installed key its address asks
/// for; `None` for an unprotected frame. The address decides the key and the
/// CCMP header has to name the same: a group key's holder, which is every
/// client of a BSS, sends no individually addressed frame with it.
fn numbered<M>(view: &Received<'_, M>, header: &RxHeader) -> Result<Option<Numbered>, RxRefusal> {
    if !header.control.protected() {
        return Ok(None);
    }
    let ccmp = view
        .bytes
        .get(usize::from(header.body)..)
        .and_then(|body| body.first_chunk::<CCMP_HEADER_LEN>())
        .and_then(|bytes| CcmpHeader::parse(*bytes).ok())
        .ok_or(RxRefusal::Undecapsulable)?;
    let under = if individual(header) {
        (ccmp.key_id() == CcmpKeyId::PAIRWISE).then_some(KeyName::Pairwise)
    } else {
        GroupKeyId::new(ccmp.key_id().value()).map(KeyName::Group)
    };
    Ok(Some(Numbered {
        under: under.ok_or(RxRefusal::NoKey)?,
        // A frame without QoS counts in TID 0's lane (IEEE Std 802.11-2024, 12.5.2.4.4, note 3).
        lane: header.qos.map_or(Tid::constant::<0>(), |qos| qos.tid()),
        number: ccmp.packet_number(),
    }))
}

/// Look whether a data frame of `sender` was taken before, and change
/// nothing: its age, when it was not. What this refuses, [`accept`] would refuse too, a frontier
/// only rising while its key lives; refused here it never moves the window
/// of an agreement, whose Sequence Number is not authenticated (IEEE Std
/// 802.11-2024, 12.5.2.3.3).
///
/// DEPARTURE: IEEE Std 802.11-2024, 10.3.2.14.3, table 10-6 (RC9 and RR4), keeps the frames of a
/// block ack agreement out of the filter of duplicates. Ours has them too. It catches two repeats
/// that nothing else does: one of a frame that was taken under the key before this one, whose new
/// packet number is no repeat, and one of the last frame before an agreement began or after it
/// ended, which its window does not know. A frame of the agreement that is no repeat never meets it:
/// the filter knows the last number taken alone, and that of a retry. Linux's mac80211 filters them
/// so too. The owner's word, 2026-12-26.
fn look<M, I: InterfaceRole, const COUNT: usize, const GROUPS: usize>(
    view: &Received<'_, M>,
    header: &RxHeader,
    sender: &mut Sender<'_, '_, '_, I, COUNT, GROUPS>,
) -> Result<Age, RxRefusal> {
    let numbered = numbered(view, header)?;
    let Checks { key, accepted } = sender.checks(numbered.as_ref().map(|numbered| numbered.under));
    let key = match numbered {
        Some(numbered) => Some((numbered, key.ok_or(RxRefusal::NoKey)?)),
        None => None,
    };
    let retry = if header.control.retry() {
        RetrySubfield::Set
    } else {
        RetrySubfield::Clear
    };
    // A group frame is not acknowledged and has no retry.
    if individual(header)
        && accepted.is_duplicate(
            retry,
            header.sequence_control,
            header.qos.map(|qos| qos.tid()),
        )
    {
        return Err(RxRefusal::Duplicate);
    }
    let Some((Numbered { lane, number, .. }, key)) = key else {
        return Ok(Age::Unknown);
    };
    // The candidate is let go: nothing is committed. Its number is above
    // every one taken of its lane.
    key.prepare(lane, number)
        .map(|_| Age::Newest)
        .map_err(|_| RxRefusal::Replayed)
}

/// Take a data frame of `sender` in its order: its packet number is its
/// lane's highest from now on, its Sequence Control the last accepted of
/// its sequence space, and a frame under the sender's own key says that it was here at `now`.
/// The key it came under; none, unprotected.
fn accept<M, I: InterfaceRole, const COUNT: usize, const GROUPS: usize>(
    view: &Received<'_, M>,
    sender: &mut Sender<'_, '_, '_, I, COUNT, GROUPS>,
    now: Instant,
) -> Result<Option<KeyName>, RxRefusal> {
    let RxHead::Frame(header) = view.head else {
        return Ok(None);
    };
    let numbered = numbered(view, header)?;
    let Checks { key, accepted } = sender.checks(numbered.as_ref().map(|numbered| numbered.under));
    let under = match numbered {
        Some(Numbered {
            under,
            lane,
            number,
        }) => {
            key.ok_or(RxRefusal::NoKey)?
                .commit_immediate(lane, number)
                .map_err(|_| RxRefusal::Replayed)?;
            Some(under)
        }
        None => None,
    };
    if individual(header) {
        accepted.accept(header.sequence_control, header.qos.map(|qos| qos.tid()));
    }
    if under == Some(KeyName::Pairwise) {
        *sender.verified = now;
    }
    Ok(under)
}

/// Whether the port's evidence says that a protected frame was decrypted and its
/// integrity checked, under the key that is installed now.
///
/// # Errors
///
/// What the evidence says instead, or that there is none.
const fn verified(crypto: RxEvidence<RxCryptoStatus>) -> Result<(), RxRefusal> {
    match crypto {
        RxEvidence::HardwareObserved(status) | RxEvidence::ProtocolValidated(status) => {
            match status {
                RxCryptoStatus::DecryptedAndIntegrityVerified => Ok(()),
                RxCryptoStatus::VerifiedUnderAnEarlierKey => Err(RxRefusal::EarlierKey),
                RxCryptoStatus::Unprotected => Err(RxRefusal::Unverified),
            }
        }
        RxEvidence::Unavailable => Err(RxRefusal::Unverified),
    }
}

/// The payload of a frame's `bytes`: after its MAC header and,
/// when protected, the CCMP header the port keeps; to the end of the bytes
/// (the port's bytes end at the body: a MIC the hardware checked is not in
/// them).
fn payload_of<'f>(header: &RxHeader, bytes: &'f [u8]) -> Option<&'f [u8]> {
    let hidden = if header.control.protected() {
        CCMP_HEADER_LEN
    } else {
        0
    };
    bytes.get(usize::from(header.body).checked_add(hidden)?..)
}

/// The body of the data MPDU of `header` in `bytes`, when it carries whole MSDUs between a station and
/// its access point; `None` of any other. The header was read once, as the unit was staged.
fn whole_body<'f>(header: &RxHeader, bytes: &'f [u8]) -> Option<&'f [u8]> {
    let whole = header.control.carries_msdu()
        && !header.control.more_fragments()
        && header.sequence_control.fragment().get() == 0;
    let between = matches!(header.control.ds(), 1 | 2);
    (whole && between).then(|| payload_of(header, bytes))?
}

/// How a data frame is addressed, from its DS bits: from the DS to a
/// station, or to the DS from a client (IEEE Std 802.11-2024, 9.2.4.1.4).
const fn role_of(header: &RxHeader) -> DataInterfaceRole {
    match header.control.ds() {
        2 => DataInterfaceRole::Station,
        _ => DataInterfaceRole::AccessPoint,
    }
}

/// What a data frame carries, as its LLC and SNAP say: read once, and handed on with the frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Carries {
    /// One MSDU of this EtherType, whose payload lies there.
    One(EtherType, Span),
    /// An A-MSDU, whose MSDUs are read as the network is asked for their places.
    Several,
    /// None that decapsulates, or a part of one.
    Unread,
}

impl Carries {
    fn of(header: &RxHeader, bytes: &[u8]) -> Self {
        if header.qos.is_some_and(|qos| qos.amsdu()) {
            return Self::Several;
        }
        let one = || {
            let octets = whole_body(header, bytes)?;
            let (ether_type, payload) = msdu_of_body(octets).ok()?;
            // It lies at the end of the frame's bytes.
            let at = bytes.len().saturating_sub(payload.len());
            Some(Self::One(ether_type, Span::new(at, payload.len())?))
        };
        one().unwrap_or(Self::Unread)
    }

    /// Whether the frame is EAPOL: one MSDU of its EtherType. Inside an
    /// A-MSDU it is refused with the unit ([`RxRefusal::AggregatedEapol`]).
    const fn eapol(self) -> bool {
        matches!(self, Self::One(EtherType::EAPOL, _))
    }
}

/// Whether an MSDU of an A-MSDU is the network's.
enum Subframe {
    Taken,
    /// It is a group's, and the interface sent it itself.
    Returned,
}

/// What of the A-MSDU in the frame of `header` the MSDU from `source` to `destination` is, for the
/// interface at `own`.
///
/// To a station each is for the frame's receiver or for a group, so only for groups in a frame
/// to one, and each source is one device's. To an access point each source is the frame's
/// transmitter (IEEE Std 802.11-2024, 10.11).
///
/// # Errors
///
/// The frame may not carry it, and is refused whole.
fn subframe(
    header: &RxHeader,
    own: Option<Eui48>,
    (destination, source): (Eui48, Eui48),
) -> Result<Subframe, RxRefusal> {
    let one = |address| IndividualAddress::new(address).is_some();
    let carried = match role_of(header) {
        DataInterfaceRole::Station => {
            (destination == header.receiver || !one(destination)) && one(source)
        }
        DataInterfaceRole::AccessPoint => source == header.transmitter,
    };
    if !carried {
        return Err(RxRefusal::AmsduAddresses);
    }
    let returned = matches!(role_of(header), DataInterfaceRole::Station)
        && !one(destination)
        && own == Some(source);
    Ok(if returned {
        Subframe::Returned
    } else {
        Subframe::Taken
    })
}

/// Where the MSDUs of a data unit lie, read whole. A group's that the interface at `own` sent
/// itself is left out of an A-MSDU, whose others go on (IEEE Std 802.11-2024, 10.2.8); alone it was
/// refused before the reorder ([`returned`]).
fn msdus(
    (header, bytes): (&RxHeader, &[u8]),
    own: Option<Eui48>,
    carries: Carries,
) -> Result<Msdus, RxRefusal> {
    match carries {
        Carries::One(ether_type, payload) => {
            let (destination, source) = match role_of(header) {
                DataInterfaceRole::Station => (header.receiver, header.address3),
                DataInterfaceRole::AccessPoint => (header.address3, header.transmitter),
            };
            return Ok(Msdus::One {
                destination,
                source,
                ether_type,
                payload,
            });
        }
        Carries::Several => {}
        Carries::Unread => return Err(RxRefusal::Undecapsulable),
    }
    let octets = whole_body(header, bytes).ok_or(RxRefusal::Undecapsulable)?;
    // It lies at the end of the frame's bytes.
    let body = bytes.len().saturating_sub(octets.len());
    let frames = amsdu_of_body(octets).map_err(|_| RxRefusal::Undecapsulable)?;
    let (mut count, mut ours) = (0_u16, 0_u16);
    for frame in frames {
        let frame = frame.map_err(|_| RxRefusal::Undecapsulable)?;
        match subframe(header, own, (frame.destination, frame.source))? {
            Subframe::Taken if frame.ether_type == EtherType::EAPOL => {
                // Alone it went to the controller.
                return Err(RxRefusal::AggregatedEapol);
            }
            Subframe::Taken => count = count.saturating_add(1),
            Subframe::Returned => ours = ours.saturating_add(1),
        }
    }
    match (count, ours) {
        (0, 0) => Err(RxRefusal::Undecapsulable),
        (0, _) => Err(RxRefusal::Own),
        (count, ours) => Ok(Msdus::Aggregate {
            subframes: Span::new(body, octets.len()).ok_or(RxRefusal::Undecapsulable)?,
            count,
            returned: own.filter(|_| ours > 0),
        }),
    }
}
