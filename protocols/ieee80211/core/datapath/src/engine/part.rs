//! A part of the engine: one interface, with all that has its role. Its peers and their links,
//! the BSS its chains contend by, its keys, groups, receive agreements and rule.
//!
//! [`Parts`] is what the radio asks of its parts, and nothing else crosses. A view of a part
//! ([`FlowingData`](super::FlowingData) and what it lends) reaches the part itself.

use super::keys::{KeyAir, PeerKey};
use super::receive::{Links, Receive, Section};
use super::senders::Senders;
use super::{
    Agreements, BackoffSource, BlockAckAction, BssData, Carriage, Carrying, Data, DataEvent,
    DataPlane, EnginePort, EngineTx, EventSink, FrontLength, GroupKey, GroupPlace, Hold, Instant,
    InterfaceRights, InterfaceRole, Kept, KeyIs, KeyWritten, LinkProtection, NotLaid,
    NotRenumbered, Peer, PlanRates, QueueId, RX_BLOCK_ACK_WINDOW, ReceivePolicy, Receives,
    RulePlace, RxBlockAckStorage, Starting, Told, TxTypes, WmmUserPriority, withdraw_queue,
};
use crate::names::{PeerOf, QueueOf, Whose};
use crate::plane::{IntakeRefusal, PeerLink, transmissions};
use crate::queues::{PeerSet, QueueSet};
use crate::record::{Attempt, Ended, settle_one};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, OpenGate, PortBase, Received, Station, UnitHandle,
};

/// One interface of role `I` on the port `P`: `COUNT` peers, each with a pairwise key's place,
/// `GROUPS` group key slots, `AGREEMENTS` receive agreements and the receive window `WINDOW`
/// (16 unless the composition names another, from 1 to the port's `rx_block_ack_max_window`;
/// the reorder holds a window of frames, `WINDOW < STAGING`).
///
/// Its places are built once for the installation's life: they stay while the data flows and
/// while it is stopped, and rest at each radio's stop.
pub struct Part<
    'id,
    P: TxTypes + PortBase<'id>,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> {
    pub(super) data: Data,
    /// The data plane: the BSS and each peer, with all that its link is.
    pub(super) plane: DataPlane<P::Caps, P::Link<I>, Kept, I, COUNT>,
    /// The peers' pairwise key places, each with the write that waits for its
    /// peer's air.
    pub(super) keys: [PeerKey<'id, I>; COUNT],
    /// The group key places: a station's hold the keys it receives group
    /// frames with, at most one of a key ID; an access point's stay empty
    /// until step 16 installs its keys through the engine.
    pub(super) groups: [GroupPlace<'id, I, GroupKey>; GROUPS],
    /// The peers' receive agreements and the reorder.
    pub(super) agreements: Agreements<'id, I, P::Caps, COUNT, AGREEMENTS, WINDOW>,
    /// The interface's receive rule's place, off: the engine holds it idle,
    /// its controller asks for its rule (step 16 sets it through the
    /// engine).
    pub(super) rule: RulePlace<'id, I>,
}

impl<
    'id,
    P: TxTypes + PortBase<'id>,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Part<'id, P, I, COUNT, GROUPS, AGREEMENTS, WINDOW>
{
    /// The part of its interface's `rights`, at rest, in the BSS `bss`.
    pub(super) fn new(
        bss: BssData<P::Caps>,
        rights: InterfaceRights<'id, I, COUNT, GROUPS, AGREEMENTS>,
        policy: ReceivePolicy,
    ) -> Self {
        let InterfaceRights {
            pairwise,
            groups,
            agreements,
            receive: rule,
        } = rights;
        Self {
            data: Data::Rested,
            plane: DataPlane::new(bss),
            keys: pairwise.map(PeerKey::new),
            groups: groups.map(GroupPlace::new),
            agreements: RxBlockAckStorage::new(agreements, policy.gap, policy.agreements),
            rule: RulePlace::new(rule),
        }
    }

    /// The part's state, for the search that merges equal states.
    #[cfg(test)]
    pub(super) fn key(&self) -> std::string::String
    where
        P::Link<I>: core::fmt::Debug,
    {
        std::format!(
            "{:?} {:?}|{}",
            self.keys
                .iter()
                .map(PeerKey::describe)
                .collect::<std::vec::Vec<_>>(),
            self.groups
                .iter()
                .map(|group| group.live().map(GroupKey::key))
                .collect::<std::vec::Vec<_>>(),
            self.plane.key(Kept::key)
        )
    }
}

/// What an interface's data is, or a radio's: flowing while any interface's does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataIs {
    Flowing,
    /// It is stopped: its places rest at the radio's stop.
    Stopped,
    /// Its places rest.
    Rested,
}

/// Whether a received unit is kept in the port's last free place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LastPlace {
    /// It is: a hole gives way.
    Taken,
    /// A place is free yet.
    Free,
}

/// A part, as a view of it is typed: how it names its peers, and what its data is.
pub trait Interface {
    type Peer: Copy;

    fn data(&self) -> DataIs;
}

/// The parts of a radio that have the part `M`.
pub trait Has<M> {
    /// The own addresses of the installation's interfaces.
    type Addresses;

    fn part(&self) -> &M;
    fn part_mut(&mut self) -> &mut M;
    /// The address of `M` among them.
    fn own(addresses: Self::Addresses) -> IndividualAddress;
}

/// The own addresses of a radio's station and access point, two different ones: a frame to
/// one of them is that interface's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BothAddresses {
    station: IndividualAddress,
    access_point: IndividualAddress,
}

impl BothAddresses {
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
>
{
    /// Whose a peer of the radio is, and its name there.
    type Whose;

    /// Whose `peer` is.
    fn whose(peer: Peer<PEERS>) -> Self::Whose;

    /// What the data is.
    fn data(&self) -> DataIs;

    /// The peers whose data goes: linked, not held, no write of their key
    /// waiting for the air.
    fn going(&self) -> PeerSet<PEERS>;

    /// `peer`'s link, when it has one.
    fn link_of(&self, peer: Peer<PEERS>) -> Option<&PeerLink>;

    /// Since when `peer`'s link is held; `None` for one that carries, or none.
    fn held_since(&self, peer: Peer<PEERS>) -> Option<Instant>;

    /// The TID that what the network asked for goes by to `peer` now
    /// ([`DataPlane::tid`]).
    fn tid(&self, peer: Peer<PEERS>, asked: WmmUserPriority) -> Option<WmmUserPriority>;

    /// The queues of `among` that buffers are granted for: whose TID is not named, and whose
    /// link has its key when it is protected.
    fn grantees(&self, among: QueueSet<PEERS>) -> QueueSet<PEERS>;

    /// How long the front of `queue`'s next frame is, when a buffer may be lent for it
    /// ([`DataPlane::may_lend`]).
    fn may_lend(
        &self,
        port: &P,
        bars: impl Fn(QueueId<PEERS>) -> bool,
        queue: QueueId<PEERS>,
    ) -> Option<FrontLength>;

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
    ) -> Result<(), NotLaid<IntakeRefusal>>;

    /// Publish the frames at the head of `queue`, or withdraw a head that is not to go any
    /// more ([`DataPlane::attempt`]).
    fn attempt<R, E, D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        queue: QueueId<PEERS>,
        starting: &mut Starting<'_, R, D>,
        events: &mut E,
    ) -> Attempt
    where
        R: PlanRates<'id, P::Caps, PEERS>,
        E: EventSink<DataEvent>,
        D: BackoffSource;

    /// Settle the first chain the port ended, by the BSS and the link of the part its queue
    /// is of ([`DataPlane::completed`]).
    fn completed<R, E>(
        &mut self,
        port: &mut P,
        now: Instant,
        rates: &mut R,
        events: &mut E,
    ) -> Option<Ended<P::Ack, P::BlockAck, P::Denial, PEERS>>
    where
        R: PlanRates<'id, P::Caps, PEERS>,
        E: EventSink<DataEvent>;

    /// Write `peer`'s key that waits, once its air is quiet: what was written last. `None` when
    /// none waits, its air is not quiet, or its interface's data does not flow.
    fn write_key<E: EventSink<DataEvent>>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) -> Option<KeyWritten>;

    /// Tell each draining TID whose list in the port is empty its number
    /// ([`Told::tid_named`]).
    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C);

    /// A round began: the receive agreements' waits ([`Links::tick`]).
    fn tick<N, C: Told<'id>>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>);

    /// A Block Ack Action of `peer` that the controller verified, for its agreements.
    fn verified<N, C: Told<'id>>(
        &mut self,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        peer: Peer<PEERS>,
        action: BlockAckAction,
    );

    /// Whether the link that a frame from `transmitter` to `receiver` came on carries; `None`
    /// for one of no link of ours.
    fn carrying(&self, receiver: Eui48, transmitter: Eui48) -> Option<Carrying>;

    /// Take the staged unit of `handle`: the part it is for does ([`Receive::staged`]), or it
    /// is nobody's ([`Receive::foreign`]).
    fn staged<N: Receives<P::Lent>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id>,
    ) -> LastPlace;

    /// Deliver what the reorder released ([`Receive::ready`]).
    fn ready<N: Receives<P::Lent>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    );

    /// The agreement whose hole is the oldest of all stops waiting: what it retained behind
    /// it is released.
    fn hole_gives_way(&mut self, now: Instant);

    /// The units the receive agreements retain.
    fn retained(&self) -> usize;

    /// The earliest deadline of the receive agreements.
    fn deadline(&self) -> Option<Instant>;
}

/// The answer of the only part.
macro_rules! alone {
    ($parts:expr, $peer:expr, |$part:ident, $own:ident| $answer:expr) => {{
        let ($part,) = $parts;
        let $own = PeerOf::<I, PEERS>::alone($peer);
        $answer
    }};
}

/// The answer of the part of [`Both`] that has the peer.
macro_rules! whose {
    ($parts:expr, $peer:expr, |$part:ident, $own:ident| $answer:expr) => {{
        let (station, access_point) = $parts;
        match Whose::<CLIENTS>::of($peer) {
            Whose::AccessPoint => {
                let ($part, $own) = (station, PeerOf::ACCESS_POINT);
                $answer
            }
            Whose::Client(client) => {
                let ($part, $own) = (access_point, client);
                $answer
            }
        }
    }};
}

/// The questions of one peer or queue, answered by the part `$at` finds: the same for each
/// tuple of parts. `$at!(parts, peer, |part, own| answer)` names the part, and the peer as it does.
macro_rules! of_one_part {
    ($at:ident) => {
        fn link_of(&self, peer: Peer<PEERS>) -> Option<&PeerLink> {
            $at!(self, peer, |part, own| part.plane.link_of(own))
        }

        fn held_since(&self, peer: Peer<PEERS>) -> Option<Instant> {
            $at!(self, peer, |part, own| part.held_since(own))
        }

        fn tid(&self, peer: Peer<PEERS>, asked: WmmUserPriority) -> Option<WmmUserPriority> {
            $at!(self, peer, |part, own| part.plane.tid(own, asked))
        }

        fn grantees(&self, mut among: QueueSet<PEERS>) -> QueueSet<PEERS> {
            for queue in among.each() {
                if !$at!(self, queue.peer(), |part, own| part
                    .takes_grants(own.queue(queue.tid())))
                {
                    among.remove(queue);
                }
            }
            among
        }

        fn may_lend(
            &self,
            port: &P,
            bars: impl Fn(QueueId<PEERS>) -> bool,
            queue: QueueId<PEERS>,
        ) -> Option<FrontLength> {
            $at!(self, queue.peer(), |part, own| part
                .plane
                .may_lend(port, bars, own.queue(queue.tid()))
                .ok())
        }

        fn lay<const MSDU: usize>(
            &mut self,
            port: &mut P,
            peer: Peer<PEERS>,
            room: P::Room,
            payload: Length<MSDU>,
            now: Instant,
        ) -> Result<(), NotLaid<IntakeRefusal>> {
            $at!(self, peer, |part, own| {
                let Part { plane, keys, .. } = part;
                plane.lay(port, own, room, payload, now, || {
                    own.index().slot(keys).transmit()
                })
            })
        }

        fn attempt<R, E, D>(
            &mut self,
            port: &mut P,
            gate: &OpenGate<'_, 'id>,
            queue: QueueId<PEERS>,
            starting: &mut Starting<'_, R, D>,
            events: &mut E,
        ) -> Attempt
        where
            R: PlanRates<'id, P::Caps, PEERS>,
            E: EventSink<DataEvent>,
            D: BackoffSource,
        {
            $at!(self, queue.peer(), |part, own| {
                let queue = own.queue(queue.tid());
                part.plane.attempt(port, gate, queue, starting, events)
            })
        }

        fn completed<R, E>(
            &mut self,
            port: &mut P,
            now: Instant,
            rates: &mut R,
            events: &mut E,
        ) -> Option<Ended<P::Ack, P::BlockAck, P::Denial, PEERS>>
        where
            R: PlanRates<'id, P::Caps, PEERS>,
            E: EventSink<DataEvent>,
        {
            let parts = &*self;
            let ended = settle_one(
                port,
                |queue| $at!(parts, queue.peer(), |part, _own| part.plane.settling(now)),
                |queue, record| {
                    $at!(parts, queue.peer(), |part, own| part
                        .plane
                        .current(own, record))
                },
                |queue| transmissions(rates, queue),
                events,
            )?;
            let queue = ended.queue;
            $at!(self, queue.peer(), |part, own| part
                .plane
                .settled(own.queue(queue.tid()), &ended));
            Some(ended)
        }

        fn write_key<E: EventSink<DataEvent>>(
            &mut self,
            peer: Peer<PEERS>,
            port: &mut P,
            events: &mut E,
        ) -> Option<KeyWritten> {
            $at!(self, peer, |part, own| part.write_key(own, port, events))
        }

        fn verified<N, C: Told<'id>>(
            &mut self,
            section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
            peer: Peer<PEERS>,
            action: BlockAckAction,
        ) {
            $at!(self, peer, |part, own| part
                .links()
                .verified(section, own, action));
        }
    };
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    I: InterfaceRole,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> Parts<'id, P, PEERS, BYTES, FRAMES> for (Part<'id, P, I, PEERS, GROUPS, AGREEMENTS, WINDOW>,)
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    type Whose = PeerOf<I, PEERS>;

    fn whose(peer: Peer<PEERS>) -> PeerOf<I, PEERS> {
        PeerOf::alone(peer)
    }

    of_one_part!(alone);

    fn data(&self) -> DataIs {
        self.0.data()
    }

    fn going(&self) -> PeerSet<PEERS> {
        self.0.going(PeerSet::EMPTY)
    }

    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        self.0.tell_drained(port, told);
    }

    fn tick<N, C: Told<'id>>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>) {
        self.0.links().tick(section);
    }

    fn carrying(&self, receiver: Eui48, transmitter: Eui48) -> Option<Carrying> {
        self.0.carrying(receiver, transmitter)
    }

    fn staged<N: Receives<P::Lent>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id>,
    ) -> LastPlace {
        if self.0.hears(&section.view(&handle)) {
            receive.staged(section, self.0.links(), 0, handle)
        } else {
            receive.foreign(section, handle);
            LastPlace::Free
        }
    }

    fn ready<N: Receives<P::Lent>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        receive.ready(section, self.0.links(), 0);
    }

    fn hole_gives_way(&mut self, now: Instant) {
        self.0.agreements.hole_gives_way(now, &mut ());
    }

    fn retained(&self) -> usize {
        self.0.agreements.retained()
    }

    fn deadline(&self) -> Option<Instant> {
        self.0.agreements.deadline()
    }
}

/// The parts of a radio that is a station and an access point of `CLIENTS` clients.
pub type Both<
    'id,
    P,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> = (
    Part<'id, P, Station, 1, STATION_GROUPS, STATION_AGREEMENTS, WINDOW>,
    Part<'id, P, AccessPoint, CLIENTS, GROUPS, AGREEMENTS, WINDOW>,
);

/// Both are asked, the station first; a received frame is for one of them at most, as each
/// hears its own address and direction alone.
impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    const PEERS: usize,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> Parts<'id, P, PEERS, BYTES, FRAMES>
    for Both<'id, P, CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS, WINDOW>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    type Whose = Whose<CLIENTS>;

    fn whose(peer: Peer<PEERS>) -> Whose<CLIENTS> {
        Whose::of(peer)
    }

    of_one_part!(whose);

    fn data(&self) -> DataIs {
        let (station, access_point) = self;
        match (station.data(), access_point.data()) {
            (DataIs::Flowing, _) | (_, DataIs::Flowing) => DataIs::Flowing,
            (DataIs::Stopped, _) | (_, DataIs::Stopped) => DataIs::Stopped,
            (DataIs::Rested, DataIs::Rested) => DataIs::Rested,
        }
    }

    fn going(&self) -> PeerSet<PEERS> {
        let (station, access_point) = self;
        access_point.going(station.going(PeerSet::EMPTY))
    }

    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        let (station, access_point) = self;
        station.tell_drained(port, told);
        access_point.tell_drained(port, told);
    }

    fn tick<N, C: Told<'id>>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>) {
        let (station, access_point) = self;
        station.links().tick(section);
        access_point.links().tick(section);
    }

    fn carrying(&self, receiver: Eui48, transmitter: Eui48) -> Option<Carrying> {
        let (station, access_point) = self;
        station
            .carrying(receiver, transmitter)
            .or_else(|| access_point.carrying(receiver, transmitter))
    }

    fn staged<N: Receives<P::Lent>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id>,
    ) -> LastPlace {
        let (station, access_point) = self;
        let view = section.view(&handle);
        if station.hears(&view) {
            let others = access_point.agreements.retained();
            receive.staged(section, station.links(), others, handle)
        } else if access_point.hears(&view) {
            let others = station.agreements.retained();
            receive.staged(section, access_point.links(), others, handle)
        } else {
            receive.foreign(section, handle);
            LastPlace::Free
        }
    }

    fn ready<N: Receives<P::Lent>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        let (station, access_point) = self;
        receive.ready(section, station.links(), access_point.agreements.retained());
        receive.ready(section, access_point.links(), station.agreements.retained());
    }

    fn hole_gives_way(&mut self, now: Instant) {
        let (station, access_point) = self;
        match (station.agreements.hole(), access_point.agreements.hole()) {
            (Some(first), Some(second)) if second < first => {
                access_point.agreements.hole_gives_way(now, &mut ());
            }
            (None, Some(_)) => access_point.agreements.hole_gives_way(now, &mut ()),
            (Some(_) | None, _) => station.agreements.hole_gives_way(now, &mut ()),
        }
    }

    fn retained(&self) -> usize {
        let (station, access_point) = self;
        station
            .agreements
            .retained()
            .saturating_add(access_point.agreements.retained())
    }

    fn deadline(&self) -> Option<Instant> {
        let (station, access_point) = self;
        let deadlines = [
            station.agreements.deadline(),
            access_point.agreements.deadline(),
        ];
        deadlines.into_iter().flatten().min()
    }
}

impl<
    'id,
    P: TxTypes + PortBase<'id>,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Interface for Part<'id, P, I, COUNT, GROUPS, AGREEMENTS, WINDOW>
{
    type Peer = PeerOf<I, COUNT>;

    fn data(&self) -> DataIs {
        match self.data {
            Data::Flowing(_) => DataIs::Flowing,
            Data::Stopped => DataIs::Stopped,
            Data::Rested => DataIs::Rested,
        }
    }
}

impl<M> Has<M> for (M,) {
    type Addresses = IndividualAddress;

    fn part(&self) -> &M {
        &self.0
    }

    fn part_mut(&mut self) -> &mut M {
        &mut self.0
    }

    fn own(addresses: IndividualAddress) -> IndividualAddress {
        addresses
    }
}

impl<
    'id,
    P: TxTypes + PortBase<'id>,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Has<Part<'id, P, Station, 1, STATION_GROUPS, STATION_AGREEMENTS, WINDOW>>
    for Both<'id, P, CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS, WINDOW>
{
    type Addresses = BothAddresses;

    fn part(&self) -> &Part<'id, P, Station, 1, STATION_GROUPS, STATION_AGREEMENTS, WINDOW> {
        &self.0
    }

    fn part_mut(
        &mut self,
    ) -> &mut Part<'id, P, Station, 1, STATION_GROUPS, STATION_AGREEMENTS, WINDOW> {
        &mut self.0
    }

    fn own(addresses: BothAddresses) -> IndividualAddress {
        addresses.station
    }
}

impl<
    'id,
    P: TxTypes + PortBase<'id>,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Has<Part<'id, P, AccessPoint, CLIENTS, GROUPS, AGREEMENTS, WINDOW>>
    for Both<'id, P, CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS, WINDOW>
{
    type Addresses = BothAddresses;

    fn part(&self) -> &Part<'id, P, AccessPoint, CLIENTS, GROUPS, AGREEMENTS, WINDOW> {
        &self.1
    }

    fn part_mut(&mut self) -> &mut Part<'id, P, AccessPoint, CLIENTS, GROUPS, AGREEMENTS, WINDOW> {
        &mut self.1
    }

    fn own(addresses: BothAddresses) -> IndividualAddress {
        addresses.access_point
    }
}

impl<
    'id,
    P: TxTypes + PortBase<'id>,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Part<'id, P, I, COUNT, GROUPS, AGREEMENTS, WINDOW>
{
    /// Who sends to the interface.
    pub(super) fn links(
        &mut self,
    ) -> Links<'_, 'id, P::Link<I>, I, P::Caps, COUNT, GROUPS, AGREEMENTS, WINDOW> {
        let Self {
            data,
            plane,
            keys,
            groups,
            agreements,
            ..
        } = self;
        Links {
            senders: Senders {
                data: *data,
                plane,
                keys,
                groups,
            },
            agreements,
        }
    }

    /// Whether a received frame is for the interface.
    fn hears<M>(&self, view: &Received<'_, M>) -> bool {
        self.data.hears::<I, M>(view)
    }

    /// Whether the link that a frame from `transmitter` to `receiver` came on carries;
    /// `None` for one of no link of the interface.
    fn carrying(&self, receiver: Eui48, transmitter: Eui48) -> Option<Carrying> {
        if !self.data.addressed::<I>(receiver) {
            return None;
        }
        let (peer, _) = self.plane.at(transmitter)?;
        Some(self.plane.linked(peer)?.kept.carriage.is())
    }

    /// Since when `peer`'s link is held.
    fn held_since(&self, peer: PeerOf<I, COUNT>) -> Option<Instant> {
        match self.plane.linked(peer)?.kept.carriage {
            Carriage::Held { since } => Some(since),
            Carriage::Carrying => None,
        }
    }

    /// `going` with the interface's peers whose data goes: linked, not held, no write of
    /// their key waiting for the air.
    fn going<const PEERS: usize>(&self, mut going: PeerSet<PEERS>) -> PeerSet<PEERS> {
        for peer in PeerOf::every() {
            if let Some(linked) = self.plane.linked(peer)
                && linked.kept.carriage == Carriage::Carrying
                && peer.index().entry(&self.keys).is() != KeyIs::Writing
            {
                going.insert(peer.peer());
            }
        }
        going
    }

    /// Whether `queue`'s intake waits for a number the controller names.
    fn named(&self, queue: QueueOf<I, COUNT>) -> bool {
        let linked = self.plane.linked(queue.peer());
        linked.is_some_and(|linked| linked.kept.hold.tid() == Some(queue.tid()))
    }

    /// Whether `queue` is one that buffers are granted for: its TID is not named, and a
    /// protected link has its key.
    fn takes_grants(&self, queue: QueueOf<I, COUNT>) -> bool {
        let peer = queue.peer();
        // A TID that is named is lent nothing: its list empties.
        let keyed = self.plane.link_of(peer).is_some_and(|link| {
            link.header.protection() != LinkProtection::Ccmp
                || peer.index().entry(&self.keys).is() == KeyIs::Installed
        });
        !self.named(queue) && keyed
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
    ) -> Option<KeyWritten>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        // Stopped data writes no key: the radio's stop ends the run's.
        if !matches!(self.data, Data::Flowing(_))
            || peer.index().entry(&self.keys).is() != KeyIs::Writing
            || !quiet(port, peer.peer())
        {
            return None;
        }
        let mut last = None;
        // A removal and the next key's installation at most.
        for _ in 0..2 {
            let Some(written) = peer.index().slot(&mut self.keys).write(port) else {
                break;
            };
            // What the port holds unpublished was written under the old
            // key: it takes the numbers of the one that replaces it, or is
            // withdrawn, its numbers back. Nothing is published between a
            // removal and the installation after it.
            let next = peer.index().entry(&self.keys).is();
            match (last, written, next) {
                (None, KeyWritten::Removed, KeyIs::Writing) => {}
                (Some(KeyWritten::Removed), KeyWritten::Installed, _) => {
                    self.rekeyed(peer, port, events);
                }
                _ => self.keyed(peer, port, events),
            }
            last = Some(written);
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
        let plane = &mut self.plane;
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
        for tid in WmmUserPriority::ALL {
            let queue = peer.queue(tid);
            let renumbered = match peer.index().slot(&mut self.keys).air() {
                KeyAir::Quiet(Some(numbers)) => self.plane.renumber(queue, port, numbers, events),
                KeyAir::Quiet(None) | KeyAir::Waits => Err(NotRenumbered),
            };
            if let Err(NotRenumbered) = renumbered {
                self.left_behind(queue, port, events);
            }
        }
    }

    /// Tell each draining TID whose list in the port is empty its number
    /// ([`Told::tid_named`]).
    fn tell_drained<C: Told<'id>, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &P,
        told: &mut C,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        if !matches!(self.data, Data::Flowing(_)) {
            return;
        }
        for peer in PeerOf::every() {
            let Some(linked) = self.plane.linked_mut(peer) else {
                continue;
            };
            let Hold::Draining(tid) = linked.kept.hold else {
                continue;
            };
            // None of its numbers waits in the port or is on the air.
            // What is being written for it takes the next ones.
            let now = port.queue(peer.queue(tid).id());
            if now.laid.get() != 0 || now.lent.get() != 0 {
                continue;
            }
            let number = linked.numbers.next(tid);
            linked.kept.hold = Hold::Named(tid, number);
            told.tid_named(peer.peer::<PEERS>(), tid, number);
        }
    }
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
