//! A part of the engine: one interface, with all that has its role. Its peers and their links,
//! the BSS its chains contend by, its keys, groups, receive agreements and rule.
//!
//! [`Parts`] is what the radio asks of its parts, and nothing else crosses. A view of a part
//! ([`FlowingData`](super::FlowingData) and what it lends) reaches the part itself.

use super::keys::{KeyAir, PeerKey};
use super::receive::{Flow, Links, Receive, Rounded};
use super::senders::Senders;
use super::{
    Agreements, BackoffSource, BlockAckAction, Carriage, Data, DataEvent, DataPlane, EnginePort,
    EngineTx, EventSink, FrontLength, GroupKey, GroupPlace, GroupSlot, Hold, Instant,
    InterfaceRole, Kept, KeyIs, KeyWritten, LinkProtection, NotLaid, NotRenumbered, PairwiseSlot,
    Peer, PlanRates, QueueId, RX_BLOCK_ACK_WINDOW, ReceiveOff, Receives, RulePlace, Starting, Told,
    Turn, TxTypes, WmmUserPriority, withdraw_queue,
};
use crate::plane::{IntakeRefusal, PeerLink};
use crate::queues::{PeerSet, QueueSet};
use crate::record::{Attempt, Ended};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{OpenGate, PortBase};

/// One interface of role `I` on the port `P`: `PEERS` peers, each with a pairwise key's place,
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
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> {
    pub(super) data: Data,
    /// The data plane: the BSS and each peer, with all that its link is.
    pub(super) plane: DataPlane<P::Caps, P::Link<I>, Kept, PEERS>,
    /// The peers' pairwise key places, each with the write that waits for its
    /// peer's air.
    pub(super) keys: [PeerKey<'id, I>; PEERS],
    /// The group key places: a station's hold the keys it receives group
    /// frames with, at most one of a key ID; an access point's stay empty
    /// until step 16 installs its keys through the engine.
    pub(super) groups: [GroupPlace<'id, I, GroupKey>; GROUPS],
    /// The peers' receive agreements and the reorder.
    pub(super) agreements: Agreements<'id, I, P::Caps, PEERS, AGREEMENTS, WINDOW>,
    /// The interface's receive rule's place, off: the engine holds it idle,
    /// its controller asks for its rule (step 16 sets it through the
    /// engine).
    pub(super) rule: RulePlace<'id, I>,
}

impl<
    'id,
    P: TxTypes + PortBase<'id>,
    I: InterfaceRole,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Part<'id, P, I, PEERS, GROUPS, AGREEMENTS, WINDOW>
{
    /// The part of `plane`, the pairwise keys' slots, the group slots, the receive agreements
    /// and the receive rule, at rest.
    pub(super) fn new(
        plane: DataPlane<P::Caps, P::Link<I>, Kept, PEERS>,
        keys: [PairwiseSlot<'id, I>; PEERS],
        groups: [GroupSlot<'id, I>; GROUPS],
        agreements: Agreements<'id, I, P::Caps, PEERS, AGREEMENTS, WINDOW>,
        rule: ReceiveOff<'id, I>,
    ) -> Self {
        Self {
            data: Data::Rested,
            plane,
            keys: keys.map(PeerKey::new),
            groups: groups.map(GroupPlace::new),
            agreements,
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
            self.plane.key(Kept::key::<PEERS>)
        )
    }
}

/// What the data is, as the radio's sections ask.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataIs {
    Flowing,
    /// It is stopped, or its places rest.
    Stopped,
}

/// What a receive round is asked for.
pub struct RoundAsked<const PEERS: usize> {
    pub(super) flow: Flow,
    /// A Block Ack Action of a peer the controller verified, for the agreements.
    pub(super) verified: Option<(Peer<PEERS>, BlockAckAction)>,
}

/// What the radio asks of its parts, a tuple of them. A question of one peer or queue is
/// answered by the part it is of.
pub trait Parts<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    const PEERS: usize,
    const BYTES: usize,
    const FRAMES: usize,
>
{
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

    /// Lay the frame the network wrote in `room` ([`DataPlane::lay`]).
    ///
    /// # Errors
    ///
    /// The frame is lost.
    fn lay<const MSDU: usize>(
        &mut self,
        port: &mut P,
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

    /// Settle the first chain the port ended ([`DataPlane::completed`]).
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
    /// none waits, or its air is not quiet.
    fn write_key<E: EventSink<DataEvent>>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) -> Option<KeyWritten>;

    /// Tell each draining TID whose list in the port is empty its number
    /// ([`Told::tid_named`]).
    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C);

    /// One receive round of `receive` over the port ([`Receive::round`]).
    fn receive<N, R, E, C, D>(
        &mut self,
        receive: &mut Receive<'id>,
        asked: RoundAsked<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rounded
    where
        N: Receives<P::Lent>,
        C: Told<'id>;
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
    fn data(&self) -> DataIs {
        match self.0.data {
            Data::Flowing(_) => DataIs::Flowing,
            Data::Stopped | Data::Rested => DataIs::Stopped,
        }
    }

    fn going(&self) -> PeerSet<PEERS> {
        self.0.going()
    }

    fn link_of(&self, peer: Peer<PEERS>) -> Option<&PeerLink> {
        self.0.plane.link_of(peer)
    }

    fn held_since(&self, peer: Peer<PEERS>) -> Option<Instant> {
        match self.0.plane.linked(peer)?.kept.carriage {
            Carriage::Held { since } => Some(since),
            Carriage::Carrying => None,
        }
    }

    fn tid(&self, peer: Peer<PEERS>, asked: WmmUserPriority) -> Option<WmmUserPriority> {
        self.0.plane.tid(peer, asked)
    }

    fn grantees(&self, mut among: QueueSet<PEERS>) -> QueueSet<PEERS> {
        for queue in among.each().filter(|queue| !self.0.takes_grants(*queue)) {
            among.remove(queue);
        }
        among
    }

    fn may_lend(
        &self,
        port: &P,
        bars: impl Fn(QueueId<PEERS>) -> bool,
        queue: QueueId<PEERS>,
    ) -> Option<FrontLength> {
        self.0.plane.may_lend(port, bars, queue).ok()
    }

    fn lay<const MSDU: usize>(
        &mut self,
        port: &mut P,
        room: P::Room,
        payload: Length<MSDU>,
        now: Instant,
    ) -> Result<(), NotLaid<IntakeRefusal>> {
        let Part { plane, keys, .. } = &mut self.0;
        plane.lay::<I, _, MSDU, BYTES, FRAMES>(port, room, payload, now, |peer| {
            peer.slot(keys).transmit()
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
        self.0.plane.attempt(port, gate, queue, starting, events)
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
        self.0.plane.completed(port, now, rates, events)
    }

    fn write_key<E: EventSink<DataEvent>>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) -> Option<KeyWritten> {
        self.0.write_key(peer, port, events)
    }

    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        self.0.tell_drained(port, told);
    }

    fn receive<N, R, E, C, D>(
        &mut self,
        receive: &mut Receive<'id>,
        asked: RoundAsked<PEERS>,
        turn: &mut Turn<'_, P, N, R, E, C, D>,
    ) -> Rounded
    where
        N: Receives<P::Lent>,
        C: Told<'id>,
    {
        let Part {
            data,
            plane,
            keys,
            groups,
            agreements,
            ..
        } = &mut self.0;
        let RoundAsked { flow, verified } = asked;
        let links = Links {
            flow,
            verified,
            senders: Senders {
                data: *data,
                plane,
                keys,
                groups,
            },
            agreements,
        };
        receive.round(turn.port, turn.network, turn.told, turn.now, links)
    }
}

impl<
    'id,
    P: TxTypes + PortBase<'id>,
    I: InterfaceRole,
    const PEERS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Part<'id, P, I, PEERS, GROUPS, AGREEMENTS, WINDOW>
{
    /// The peers whose data goes: linked, not held, no write of their key
    /// waiting for the air.
    fn going(&self) -> PeerSet<PEERS> {
        let mut going = PeerSet::EMPTY;
        for peer in Peer::every() {
            if let Some(linked) = self.plane.linked(peer)
                && linked.kept.carriage == Carriage::Carrying
                && peer.entry(&self.keys).is() != KeyIs::Writing
            {
                going.insert(peer);
            }
        }
        going
    }

    /// Whether `queue`'s intake waits for a number the controller names.
    fn named(&self, queue: QueueId<PEERS>) -> bool {
        let linked = self.plane.linked(queue.peer());
        linked.is_some_and(|linked| linked.kept.hold.tid() == Some(queue.tid()))
    }

    /// Whether `queue` is one that buffers are granted for: its TID is not named, and a
    /// protected link has its key.
    fn takes_grants(&self, queue: QueueId<PEERS>) -> bool {
        let peer = queue.peer();
        // A TID that is named is lent nothing: its list empties.
        let keyed = self.plane.link_of(peer).is_some_and(|link| {
            link.header.protection() != LinkProtection::Ccmp
                || peer.entry(&self.keys).is() == KeyIs::Installed
        });
        !self.named(queue) && keyed
    }

    /// `peer`'s key that waits is written, once its air is quiet: a removal and the next key's
    /// installation at most, told as one. What was written last.
    fn write_key<E: EventSink<DataEvent>, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) -> Option<KeyWritten>
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        if peer.entry(&self.keys).is() != KeyIs::Writing || !quiet(port, peer) {
            return None;
        }
        let mut last = None;
        // A removal and the next key's installation at most.
        for _ in 0..2 {
            let Some(written) = peer.slot(&mut self.keys).write(port) else {
                break;
            };
            // What the port holds unpublished was written under the old
            // key: it takes the numbers of the one that replaces it, or is
            // withdrawn, its numbers back. Nothing is published between a
            // removal and the installation after it.
            let next = peer.entry(&self.keys).is();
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
    fn keyed<E: EventSink<DataEvent>, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        // What is being written goes under no key any more.
        disown(peer, port);
        for tid in WmmUserPriority::ALL {
            self.left_behind(QueueId::new(peer, tid), port, events);
        }
    }

    /// Withdraw what waits in `queue`, which goes under no key any more.
    fn left_behind<E: EventSink<DataEvent>, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        queue: QueueId<PEERS>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        let went = withdraw_queue(queue, port, events);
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
    fn rekeyed<E: EventSink<DataEvent>, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        peer: Peer<PEERS>,
        port: &mut P,
        events: &mut E,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        for tid in WmmUserPriority::ALL {
            let queue = QueueId::new(peer, tid);
            let renumbered = match peer.slot(&mut self.keys).air() {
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
    fn tell_drained<C: Told<'id>, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &P,
        told: &mut C,
    ) where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    {
        if !matches!(self.data, Data::Flowing(_)) {
            return;
        }
        for peer in Peer::<PEERS>::every() {
            let Some(linked) = self.plane.linked_mut(peer) else {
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
