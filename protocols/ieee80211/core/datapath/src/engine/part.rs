//! A part of the engine: one interface, with all that has its role. Its peers and their links,
//! the BSS its chains contend by, its keys, groups, receive agreements and rule.
//!
//! [`Parts`] is what the radio asks of its parts, and nothing else crosses. A view of a part
//! ([`FlowingData`](super::FlowingData) and what it lends) reaches the part itself.

use super::group::{GROUP_CATEGORY, GROUP_TID, GroupPeer, Sleeper, WindowIs};
use super::keys::{KeyAir, PeerKey};
use super::receive::{Links, Receive, Section};
use super::senders::{At, OwnAddresses, Senders};
use super::{
    Agreements, BackoffSource, BufferedTraffic, Carriage, Carrying, DataEvent, DataPlane, Duration,
    EnginePort, EngineTx, EventSink, FrontLength, Goes, GroupKey, GroupPlace, Hold, Instant,
    InterfacePolicy, InterfaceRights, InterfaceRole, Kept, KeyIs, KeyWritten, LinkProtection,
    NotLaid, NotRenumbered, PLACES, Peer, PlanRates, QueueId, RX_BLOCK_ACK_WINDOW, Receives,
    Retrieval, RulePlace, RxBlockAckStorage, SequenceNumber, Sleep, Starting, Told, VifRole,
    WmmUserPriority, here, more_than, withdraw_queue,
};
use crate::names::{self, Member, PeerOf, QueueOf, Whose};
use crate::own::{self, Came, Fate, Owed, OwnEnded, OwnKind, PeerNow, Tried};
use crate::plane::{
    Form, IntakeRefusal, Linked, Order, PeerLink, PpduPlan, Publishing, transmissions,
};
use crate::queues::{QueueSet, TxList, TxQueues};
use crate::record::{
    Attempt, Ended, Frame, Holds, Miss, NextWindow, OwnReads, PacketNumberOf, Settled, Settling,
    What, settle_one,
};
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, DataPlanePort, HardwareIs, OpenGate, PortBase, QueueNow, Station, Stopped,
    UnitHandle, Waiting,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::RxLane;
use oer_protocols_ieee80211_wire::ccmp::CcmpKeyId;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

/// One interface of role `I` on the port `P`: `COUNT` peers, each with a pairwise key's place,
/// `GROUPS` group key slots, `AGREEMENTS` receive agreements and the receive window `WINDOW`
/// (16 unless the composition names another, from 1 to the port's `rx_block_ack_max_window`;
/// the reorder holds a window of frames, `WINDOW < STAGING`).
///
/// Its places are built once for the installation's life: they stay while the data flows and
/// while it is stopped, and rest at each radio's stop.
pub struct Part<
    'id,
    P: PortBase<'id>,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> {
    /// Its own address, which changes while the radio is stopped alone, all the
    /// installation's together ([`Parts::addresses`]).
    pub(super) own: IndividualAddress,
    pub(super) data: Data,
    /// The data plane: the BSS and each peer, with all that its link is.
    pub(super) plane: DataPlane<P::Caps, Kept, I, COUNT>,
    /// The peers' pairwise key places, each with the write that waits for its
    /// peer's air.
    pub(super) keys: [PeerKey<'id, I>; COUNT],
    /// The group key places: a station's hold the keys it receives group
    /// frames with, at most one of a key ID. An access point receives none from its group,
    /// and has none here: its slots are the group's own ([`GroupPeer`]).
    pub(super) groups: [GroupPlace<'id, I, GroupKey>; GROUPS],
    /// The peers' receive agreements and the reorder.
    pub(super) agreements: Agreements<'id, I, P::Caps, COUNT, AGREEMENTS, WINDOW>,
    /// The interface's receive rule's place, which its controller sets
    /// ([`FlowingData::rule`](super::FlowingData::rule)).
    pub(super) rule: RulePlace<'id, I>,
    /// Whom the last frame that it wrote itself was for.
    served: PeerOf<I, COUNT>,
}

impl<
    'id,
    P: PortBase<'id>,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Part<'id, P, I, COUNT, GROUPS, AGREEMENTS, WINDOW>
{
    /// The part of its interface's `rights`, at rest, at `own`.
    pub(super) fn new(
        own: IndividualAddress,
        interface: InterfacePolicy<P::Caps>,
        rights: InterfaceRights<'id, I, COUNT, GROUPS, AGREEMENTS>,
        gap: Duration,
    ) -> Self {
        let InterfacePolicy {
            bss,
            agreements: share,
        } = interface;
        let InterfaceRights {
            pairwise,
            groups,
            agreements,
            receive: rule,
        } = rights;
        Self {
            own,
            data: Data::Rested,
            plane: DataPlane::new(bss),
            keys: pairwise.map(PeerKey::new),
            groups: groups.map(GroupPlace::new),
            agreements: RxBlockAckStorage::new(agreements, gap, share),
            rule: RulePlace::new(rule),
            served: PeerOf::of_index(Index::residue(0)),
        }
    }

    /// The part's state, for the search that merges equal states.
    #[cfg(test)]
    pub(super) fn key(&self) -> std::string::String {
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

/// An interface's data.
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

    fn data(&self) -> Data;
}

/// The parts of a radio that have the part `M`.
pub trait Has<M> {
    fn part(&self) -> &M;
    fn part_mut(&mut self) -> &mut M;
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

    /// The own addresses of the installation's interfaces, one value.
    type Addresses;

    /// They are `addresses` from now on.
    fn addresses(&mut self, addresses: Self::Addresses);

    /// What of `peer`'s data goes now.
    fn goes(&self, peer: Peer<PEERS>) -> Goes;

    /// `peer`'s poll was answered, or nothing is left to answer it with.
    fn poll_ended(&mut self, peer: Peer<PEERS>);

    /// `peer`'s link, when it has one.
    fn link_of(&self, peer: Peer<PEERS>) -> Option<&PeerLink>;

    /// Since when `peer`'s data waits, its link held or the client asleep; `None` for one
    /// that listens and carries, or that has no link. Of a client that polled one queue goes
    /// meanwhile ([`Parts::goes`]).
    fn waits_since(&self, peer: Peer<PEERS>) -> Option<Instant>;

    /// The TID that what the network asked for goes by to `peer` now
    /// ([`DataPlane::tid`]).
    fn tid(&self, peer: Peer<PEERS>, asked: WmmUserPriority) -> Option<WmmUserPriority>;

    /// The queues of `among` that buffers are granted for: whose TID is not named, whose
    /// link has its key when it is protected, and whose client has no answer to a poll on its
    /// way.
    fn grantees(&self, among: &QueueSet<PEERS>) -> QueueSet<PEERS>;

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

    /// The oldest frame of `queue`, of the number `sequence`, was withdrawn for its buffer
    /// ([`DataPlane::gave_up`]).
    fn gave_up(&mut self, queue: QueueId<PEERS>, sequence: SequenceNumber);

    /// Publish the frames at the head of `queue`, or withdraw a head that is not to go any
    /// more ([`DataPlane::attempt`]). What it does of a poll's answer the client's state
    /// follows.
    fn attempt<R, E, D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        queue: QueueId<PEERS>,
        form: Form,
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
    ) -> Option<Settled<P::Ack, P::BlockAck, P::Denial, PEERS>>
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

    /// Whether a client whose data goes sleeps: then the access point's group waits.
    fn sleeper(&self) -> Sleeper {
        Sleeper::None
    }

    /// The group's data waited for a sleeper, and goes from `now` on.
    fn group_goes_from(&mut self, _now: Instant) {}

    /// End the group's window, when what goes in it has gone ([`GroupPeer::end_window`]).
    fn end_window(&mut self, _port: &P, _queues: &TxQueues<PEERS>) {}

    /// The queues that wait for the group's: the clients', while its window is open and a frame
    /// of it is on the air, may go, or is being written: all of the group's frames go before any
    /// frame to one client (IEEE Std 802.11-2020, 11.2.3.4).
    ///
    /// The wait for a frame that is being written has its bound: the buffer is lent as the frame
    /// before it goes, so the network has the whole flight of that one to answer.
    fn behind(&self, _port: &P) -> QueueSet<PEERS> {
        QueueSet::EMPTY
    }

    /// End the group's link ([`GroupPeer::unlink`]).
    fn unlink_group<E: EventSink<DataEvent>>(&mut self, _port: &mut P, _events: &mut E) {}

    /// The radio stopped: the group's places rest.
    fn rest_group(&mut self, _stopped: &Stopped<'id>) {}

    /// Tell each draining TID whose list in the port is empty its number
    /// ([`Told::tid_named`]).
    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C);

    /// A round read the ring: the receive agreements' waits ([`Links::tick`]).
    fn tick<N, C: Told<'id>>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>);

    /// Each interface writes what it owes a peer next, once what it wrote before left the port.
    fn write_own(&mut self, port: &mut P, now: Instant);

    /// Publish what the interfaces wrote themselves, behind the open gate. Of an access point
    /// nothing goes before the group's frames behind a DTIM beacon.
    fn publish_own<R, D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Starting<'_, R, D>,
    ) -> Publishing
    where
        R: PlanRates<'id, P::Caps, PEERS>,
        D: BackoffSource;

    /// How what the interface of `role` wrote settles.
    fn own_settling(&self, role: VifRole, now: Instant) -> Settling<'_, P::Caps>;

    /// The plan of the peer that `record`, which the interface of `role` wrote, is for, while its
    /// link holds.
    fn own_plan(&self, role: VifRole, record: &Frame) -> Option<PpduPlan<PEERS>>;

    /// A chain of what an interface wrote itself ended.
    fn own_ended(&mut self, ended: &OwnEnded);

    /// The peer whose frame from `transmitter` to `receiver` is, and whether its link carries;
    /// `None` for one of no link of ours.
    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<PEERS>, Carrying)>;

    /// The own addresses of the interfaces.
    fn own(&self) -> OwnAddresses;

    /// Take the staged unit of `handle`: the part it is for does ([`Receive::staged`]), or it
    /// is nobody's ([`Receive::foreign`]).
    fn staged<N: Receives<P::Lent, PEERS>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id>,
    ) -> LastPlace;

    /// Deliver what the reorder released ([`Receive::ready`]).
    fn ready<N: Receives<P::Lent, PEERS>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    );

    /// The agreement whose hole is the oldest of all, of the interfaces whose data flows,
    /// stops waiting: what it retained behind it is released.
    fn hole_gives_way(&mut self, now: Instant);

    /// The units the receive agreements retain.
    fn retained(&self) -> Length<PLACES>;

    /// The earliest deadline of the receive agreements of the interfaces whose data flows.
    fn deadline(&self) -> Option<Instant>;
}

/// The answer of a station alone, which has no group.
macro_rules! alone {
    ($parts:expr, $peer:expr, |$part:ident, $own:ident| $answer:expr,
        |$clients:ident, $group:ident| $of_group:expr) => {{
        let ($part,) = $parts;
        let $own = PeerOf::<Station, 1>::alone($peer);
        $answer
    }};
}

/// The answer of an access point alone: of the client that the peer is, or of the group.
macro_rules! member {
    ($parts:expr, $peer:expr, |$part:ident, $own:ident| $answer:expr,
        |$clients:ident, $group:ident| $of_group:expr) => {{
        let (access_point, group) = $parts;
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
        let (station, access_point, group) = $parts;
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
        fn link_of(&self, peer: Peer<$peers>) -> Option<&PeerLink> {
            $at!(
                self,
                peer,
                |part, own| part.plane.link_of(own),
                |_ap, group| group.link_of()
            )
        }

        fn goes(&self, peer: Peer<$peers>) -> Goes {
            $at!(self, peer, |part, own| part.goes(own), |ap, group| group
                .goes(ap.sleeper()))
        }

        fn poll_ended(&mut self, peer: Peer<$peers>) {
            $at!(
                self,
                peer,
                |part, own| part.poll_is(own, Retrieval::Nothing),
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

        fn grantees(&self, among: &QueueSet<$peers>) -> QueueSet<$peers> {
            let mut takes = QueueSet::EMPTY;
            for queue in among.each() {
                if $at!(
                    self,
                    queue.peer(),
                    |part, own| part.takes_grants(own.queue(queue.tid())),
                    |ap, group| group.goes(ap.sleeper()) != Goes::Nothing
                ) {
                    takes.insert(queue);
                }
            }
            takes
        }

        fn may_lend(
            &self,
            port: &P,
            bars: impl Fn(QueueId<$peers>) -> bool,
            queue: QueueId<$peers>,
        ) -> Option<FrontLength> {
            // A client that sleeps is sent one frame, so it is lent one buffer; one frame of the
            // group lies ahead.
            if self.goes(queue.peer()) != Goes::All && here(port, queue) != 0 {
                return None;
            }
            $at!(
                self,
                queue.peer(),
                |part, own| part.plane.may_lend(port, bars, own.queue(queue.tid())).ok(),
                |_ap, group| group.may_lend(port, bars, queue)
            )
        }

        fn lay<const MSDU: usize>(
            &mut self,
            port: &mut P,
            peer: Peer<$peers>,
            room: P::Room,
            payload: Length<MSDU>,
            now: Instant,
        ) -> Result<(), NotLaid<IntakeRefusal>> {
            $at!(
                self,
                peer,
                |part, own| {
                    let Part { plane, keys, .. } = part;
                    let key = own.index().slot(keys);
                    let place = key.at();
                    plane.lay(port, own, room, payload, now, (place, || key.transmit()))
                },
                |_ap, group| group.lay(port, room, payload, now)
            )
        }

        fn gave_up(&mut self, queue: QueueId<$peers>, sequence: SequenceNumber) {
            $at!(
                self,
                queue.peer(),
                |part, own| part.plane.gave_up(own.queue(queue.tid()), sequence),
                |_ap, _group| {}
            );
        }

        fn attempt<R, E, D>(
            &mut self,
            port: &mut P,
            gate: &OpenGate<'_, 'id>,
            queue: QueueId<$peers>,
            form: Form,
            starting: &mut Starting<'_, R, D>,
            events: &mut E,
        ) -> Attempt
        where
            R: PlanRates<'id, P::Caps, $peers>,
            E: EventSink<DataEvent>,
            D: BackoffSource,
        {
            $at!(
                self,
                queue.peer(),
                |part, own| {
                    let queue = own.queue(queue.tid());
                    let key = own.index().entry(&part.keys).installed();
                    let order = Order { form, key };
                    let did = part
                        .plane
                        .attempt(port, gate, queue, order, starting, events);
                    match (form, &did) {
                        (Form::Alone(_), Attempt::Went) => {
                            part.poll_is(own, Retrieval::Sent(queue.tid()));
                        }
                        // What answered the poll is given up; of one not answered yet the next
                        // frame does.
                        (Form::Alone(_), Attempt::Dropped) => part.answered(own, queue.tid()),
                        (Form::Alone(_), Attempt::Busy | Attempt::Waits) | (Form::Fits, _) => {}
                    }
                    did
                },
                |ap, group| {
                    let more = match form {
                        Form::Alone(more) => more,
                        Form::Fits => BufferedTraffic::Clear,
                    };
                    let air = ap.plane.air(GROUP_CATEGORY);
                    group.attempt(port, gate, air, (queue, more), starting, events)
                }
            )
        }

        fn completed<R, E>(
            &mut self,
            port: &mut P,
            now: Instant,
            rates: &mut R,
            events: &mut E,
        ) -> Option<Settled<P::Ack, P::BlockAck, P::Denial, $peers>>
        where
            R: PlanRates<'id, P::Caps, $peers>,
            E: EventSink<DataEvent>,
        {
            let parts = &*self;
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
                        |_part, _own| transmissions(rates, plan),
                        // It goes on the air once.
                        |_ap, _group| 1
                    )
                },
                OwnReads {
                    settling: |role| parts.own_settling(role, now),
                    plan: |role, record: &Frame| parts.own_plan(role, record),
                },
                events,
            )?;
            let ended = match settled {
                Settled::Data(ended) => ended,
                Settled::Own(ended) => {
                    self.own_ended(&ended);
                    return Some(Settled::Own(ended));
                }
            };
            let queue = ended.queue;
            Some(Settled::Data($at!(
                self,
                queue.peer(),
                |part, own| {
                    part.plane.settled(own.queue(queue.tid()), &ended);
                    // A single's window widens as its frame is kept, and then alone: else what
                    // answered a poll was delivered or given up.
                    if ended.window == NextWindow::Least {
                        part.answered(own, queue.tid());
                    }
                    if ended.delivered != 0 {
                        part.answered_by_another(own);
                    }
                    ended
                },
                |ap, group| {
                    ap.plane.contended(GROUP_CATEGORY, ended.window);
                    // Its window widens as its frame is kept, and then alone.
                    if ended.window == NextWindow::Widened {
                        group.kept();
                    }
                    // Nobody answers a frame to the group: it teaches nothing.
                    Ended {
                        lesson: None,
                        ..ended
                    }
                }
            )))
        }

        fn write_key<E: EventSink<DataEvent>>(
            &mut self,
            peer: Peer<$peers>,
            port: &mut P,
            events: &mut E,
        ) -> Option<KeyWritten> {
            $at!(
                self,
                peer,
                |part, own| part.write_key(own, port, events),
                |ap, group| {
                    if ap.data != Data::Flowing || !quiet(port, peer) {
                        return None;
                    }
                    group.write_key(port)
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

        fn group_goes_from(&mut self, now: Instant) {
            let $parts = self;
            let _ = $ap;
            $group.let_go(now);
        }

        fn end_window(&mut self, port: &P, queues: &TxQueues<PEERS>) {
            let $parts = self;
            let _ = $ap;
            let queue = QueueId::new(names::group(), GROUP_TID);
            $group.end_window(queue, port, more_than(queues, port, queue.peer(), 0));
        }

        fn behind(&self, port: &P) -> QueueSet<PEERS> {
            let $parts = self;
            let queue = QueueId::new(names::group(), GROUP_TID);
            let mut behind = QueueSet::EMPTY;
            // A group that has no buffer, or no key, lets the clients go: their frames may have
            // every buffer, and a key comes when its controller brings one.
            let on_air = port.queue(queue.list()).out.get() != 0;
            let may_go = here(port, queue) != 0 && $group.goes($ap.sleeper()) == Goes::First;
            if $group.window() == WindowIs::Open && (on_air || may_go) {
                for client in PeerOf::<AccessPoint, CLIENTS>::every() {
                    behind.insert_all(client.peer());
                }
            }
            behind
        }

        fn unlink_group<E: EventSink<DataEvent>>(&mut self, port: &mut P, events: &mut E) {
            let $parts = self;
            let _ = $ap;
            $group.unlink(QueueId::new(names::group(), GROUP_TID), port, events);
        }

        fn rest_group(&mut self, stopped: &Stopped<'id>) {
            let $parts = self;
            let _ = $ap;
            $group.rest(stopped);
        }
    };
}

/// The part of a radio that is a station.
pub type StationParts<
    'id,
    P,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> = (Part<'id, P, Station, 1, GROUPS, AGREEMENTS, WINDOW>,);

/// The parts of a radio that is an access point of `CLIENTS` clients: its interface, and its
/// group, which has the group key slots.
pub type AccessPointParts<
    'id,
    P,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize = RX_BLOCK_ACK_WINDOW,
> = (
    Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW>,
    GroupPeer<'id, P, GROUPS>,
);

impl<
    'id,
    P: EnginePort<'id, 1, BYTES, FRAMES>,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> Parts<'id, P, 1, BYTES, FRAMES> for StationParts<'id, P, GROUPS, AGREEMENTS, WINDOW>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    type Whose = PeerOf<Station, 1>;

    fn whose(peer: Peer<1>) -> PeerOf<Station, 1> {
        PeerOf::alone(peer)
    }

    of_one_part!(alone, 1);

    fn write_own(&mut self, port: &mut P, now: Instant) {
        self.0.write_own(port, now);
    }

    fn publish_own<R, D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Starting<'_, R, D>,
    ) -> Publishing
    where
        R: PlanRates<'id, P::Caps, 1>,
        D: BackoffSource,
    {
        self.0.publish_own(port, gate, starting)
    }

    fn own_settling(&self, _role: VifRole, now: Instant) -> Settling<'_, P::Caps> {
        self.0.plane.settling(now)
    }

    fn own_plan(&self, _role: VifRole, record: &Frame) -> Option<PpduPlan<1>> {
        self.0.own_plan(record)
    }

    fn own_ended(&mut self, ended: &OwnEnded) {
        self.0.own_ended(ended);
    }

    type Addresses = IndividualAddress;

    fn addresses(&mut self, own: IndividualAddress) {
        self.0.own = own;
    }

    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        self.0.tell_drained(port, told);
    }

    fn tick<N, C: Told<'id>>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, 1>) {
        self.0.tick(section);
    }

    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<1>, Carrying)> {
        self.0.sender(receiver, transmitter)
    }

    fn own(&self) -> OwnAddresses {
        OwnAddresses::One(VifRole::Station, self.0.own)
    }

    fn staged<N: Receives<P::Lent, 1>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, 1>,
        handle: UnitHandle<'id>,
    ) -> LastPlace {
        let own = self.own();
        let part = &mut self.0;
        match own.whose(&section.view(&handle)) {
            Some(_) if part.data == Data::Flowing => {
                receive.staged(section, part.links(), Length::ZERO, handle)
            }
            Some(_) | None => {
                receive.foreign(section, handle);
                LastPlace::Free
            }
        }
    }

    fn ready<N: Receives<P::Lent, 1>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, 1>,
    ) {
        receive.ready(section, self.0.links(), Length::ZERO);
    }

    fn hole_gives_way(&mut self, now: Instant) {
        self.0.hole_gives_way(now);
    }

    fn retained(&self) -> Length<PLACES> {
        self.0.agreements.retained()
    }

    fn deadline(&self) -> Option<Instant> {
        self.0.deadline()
    }
}

impl<
    'id,
    P: EnginePort<'id, PEERS, BYTES, FRAMES>,
    const PEERS: usize,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
    const BYTES: usize,
    const FRAMES: usize,
> Parts<'id, P, PEERS, BYTES, FRAMES>
    for AccessPointParts<'id, P, CLIENTS, GROUPS, AGREEMENTS, WINDOW>
where
    P::Ack: Copy,
    P::BlockAck: Copy,
    P::Denial: Copy,
{
    type Whose = Member<CLIENTS>;

    fn whose(peer: Peer<PEERS>) -> Member<CLIENTS> {
        Member::of(peer)
    }

    of_one_part!(member, PEERS);

    fn write_own(&mut self, port: &mut P, now: Instant) {
        self.0.write_own(port, now);
    }

    fn publish_own<R, D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Starting<'_, R, D>,
    ) -> Publishing
    where
        R: PlanRates<'id, P::Caps, PEERS>,
        D: BackoffSource,
    {
        // The group's frames go first.
        if self.behind(port) != QueueSet::EMPTY {
            return Publishing::Nothing;
        }
        self.0.publish_own(port, gate, starting)
    }

    fn own_settling(&self, _role: VifRole, now: Instant) -> Settling<'_, P::Caps> {
        self.0.plane.settling(now)
    }

    fn own_plan(&self, _role: VifRole, record: &Frame) -> Option<PpduPlan<PEERS>> {
        self.0.own_plan(record)
    }

    fn own_ended(&mut self, ended: &OwnEnded) {
        self.0.own_ended(ended);
    }

    of_the_group!((access_point, group), access_point, group);

    type Addresses = IndividualAddress;

    fn addresses(&mut self, own: IndividualAddress) {
        self.0.own = own;
    }

    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        self.0.tell_drained(port, told);
    }

    fn tick<N, C: Told<'id>>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>) {
        self.0.tick(section);
    }

    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<PEERS>, Carrying)> {
        self.0.sender(receiver, transmitter)
    }

    fn own(&self) -> OwnAddresses {
        OwnAddresses::One(VifRole::AccessPoint, self.0.own)
    }

    fn staged<N: Receives<P::Lent, PEERS>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id>,
    ) -> LastPlace {
        let own = self.own();
        let part = &mut self.0;
        match own.whose(&section.view(&handle)) {
            Some(_) if part.data == Data::Flowing => {
                receive.staged(section, part.links(), Length::ZERO, handle)
            }
            Some(_) | None => {
                receive.foreign(section, handle);
                LastPlace::Free
            }
        }
    }

    fn ready<N: Receives<P::Lent, PEERS>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        receive.ready(section, self.0.links(), Length::ZERO);
    }

    fn hole_gives_way(&mut self, now: Instant) {
        self.0.hole_gives_way(now);
    }

    fn retained(&self) -> Length<PLACES> {
        self.0.agreements.retained()
    }

    fn deadline(&self) -> Option<Instant> {
        self.0.deadline()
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
    Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW>,
    GroupPeer<'id, P, GROUPS>,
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

    of_one_part!(whose, PEERS);

    fn write_own(&mut self, port: &mut P, now: Instant) {
        self.0.write_own(port, now);
        self.1.write_own(port, now);
    }

    fn publish_own<R, D>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Starting<'_, R, D>,
    ) -> Publishing
    where
        R: PlanRates<'id, P::Caps, PEERS>,
        D: BackoffSource,
    {
        let station = self.0.publish_own(port, gate, starting);
        // The group's frames go first.
        if station != Publishing::Nothing || self.behind(port) != QueueSet::EMPTY {
            return station;
        }
        self.1.publish_own(port, gate, starting)
    }

    fn own_settling(&self, role: VifRole, now: Instant) -> Settling<'_, P::Caps> {
        match role {
            VifRole::Station => self.0.plane.settling(now),
            VifRole::AccessPoint => self.1.plane.settling(now),
        }
    }

    fn own_plan(&self, role: VifRole, record: &Frame) -> Option<PpduPlan<PEERS>> {
        match role {
            VifRole::Station => self.0.own_plan(record),
            VifRole::AccessPoint => self.1.own_plan(record),
        }
    }

    fn own_ended(&mut self, ended: &OwnEnded) {
        match ended.role {
            VifRole::Station => self.0.own_ended(ended),
            VifRole::AccessPoint => self.1.own_ended(ended),
        }
    }

    of_the_group!((_station, access_point, group), access_point, group);

    type Addresses = BothAddresses;

    fn addresses(&mut self, addresses: BothAddresses) {
        let (station, access_point, _) = self;
        station.own = addresses.station;
        access_point.own = addresses.access_point;
    }

    fn tell_drained<C: Told<'id>>(&mut self, port: &P, told: &mut C) {
        let (station, access_point, _) = self;
        station.tell_drained(port, told);
        access_point.tell_drained(port, told);
    }

    fn tick<N, C: Told<'id>>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>) {
        let (station, access_point, _) = self;
        station.tick(section);
        access_point.tick(section);
    }

    fn sender(&self, receiver: Eui48, transmitter: Eui48) -> Option<(Peer<PEERS>, Carrying)> {
        let (station, access_point, _) = self;
        station
            .sender(receiver, transmitter)
            .or_else(|| access_point.sender(receiver, transmitter))
    }

    fn own(&self) -> OwnAddresses {
        let (station, access_point, _) = self;
        OwnAddresses::Both(BothAddresses {
            station: station.own,
            access_point: access_point.own,
        })
    }

    fn staged<N: Receives<P::Lent, PEERS>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
        handle: UnitHandle<'id>,
    ) -> LastPlace {
        let own = self.own();
        let (station, access_point, _) = self;
        match own.whose(&section.view(&handle)) {
            Some(VifRole::Station) if station.data == Data::Flowing => {
                let others = access_point.agreements.retained();
                receive.staged(section, station.links(), others, handle)
            }
            Some(VifRole::AccessPoint) if access_point.data == Data::Flowing => {
                let others = station.agreements.retained();
                receive.staged(section, access_point.links(), others, handle)
            }
            Some(_) | None => {
                receive.foreign(section, handle);
                LastPlace::Free
            }
        }
    }

    fn ready<N: Receives<P::Lent, PEERS>, C: Told<'id>>(
        &mut self,
        receive: &mut Receive<'id>,
        section: &mut Section<'_, '_, 'id, P, N, C, PEERS>,
    ) {
        let (station, access_point, _) = self;
        receive.ready(section, station.links(), access_point.agreements.retained());
        receive.ready(section, access_point.links(), station.agreements.retained());
    }

    fn hole_gives_way(&mut self, now: Instant) {
        let (station, access_point, _) = self;
        match (station.hole(), access_point.hole()) {
            (Some(first), Some(second)) if second < first => access_point.hole_gives_way(now),
            (None, Some(_)) => access_point.hole_gives_way(now),
            (Some(_), _) => station.hole_gives_way(now),
            (None, None) => {}
        }
    }

    fn retained(&self) -> Length<PLACES> {
        let (station, access_point, _) = self;
        super::receive::both(
            station.agreements.retained(),
            access_point.agreements.retained(),
        )
    }

    fn deadline(&self) -> Option<Instant> {
        let (station, access_point, _) = self;
        let deadlines = [station.deadline(), access_point.deadline()];
        deadlines.into_iter().flatten().min()
    }
}

impl<
    'id,
    P: PortBase<'id>,
    I: InterfaceRole,
    const COUNT: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Interface for Part<'id, P, I, COUNT, GROUPS, AGREEMENTS, WINDOW>
{
    type Peer = PeerOf<I, COUNT>;

    fn data(&self) -> Data {
        self.data
    }
}

impl<
    'id,
    P: PortBase<'id>,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Has<Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW>>
    for AccessPointParts<'id, P, CLIENTS, GROUPS, AGREEMENTS, WINDOW>
{
    fn part(&self) -> &Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW> {
        &self.0
    }

    fn part_mut(&mut self) -> &mut Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW> {
        &mut self.0
    }
}

impl<
    'id,
    P: PortBase<'id>,
    const CLIENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Has<GroupPeer<'id, P, GROUPS>> for AccessPointParts<'id, P, CLIENTS, GROUPS, AGREEMENTS, WINDOW>
{
    fn part(&self) -> &GroupPeer<'id, P, GROUPS> {
        &self.1
    }

    fn part_mut(&mut self) -> &mut GroupPeer<'id, P, GROUPS> {
        &mut self.1
    }
}

impl<
    'id,
    P: PortBase<'id>,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Has<GroupPeer<'id, P, GROUPS>>
    for Both<'id, P, CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS, WINDOW>
{
    fn part(&self) -> &GroupPeer<'id, P, GROUPS> {
        &self.2
    }

    fn part_mut(&mut self) -> &mut GroupPeer<'id, P, GROUPS> {
        &mut self.2
    }
}

impl<M> Has<M> for (M,) {
    fn part(&self) -> &M {
        &self.0
    }

    fn part_mut(&mut self) -> &mut M {
        &mut self.0
    }
}

impl<
    'id,
    P: PortBase<'id>,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Has<Part<'id, P, Station, 1, STATION_GROUPS, STATION_AGREEMENTS, WINDOW>>
    for Both<'id, P, CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS, WINDOW>
{
    fn part(&self) -> &Part<'id, P, Station, 1, STATION_GROUPS, STATION_AGREEMENTS, WINDOW> {
        &self.0
    }

    fn part_mut(
        &mut self,
    ) -> &mut Part<'id, P, Station, 1, STATION_GROUPS, STATION_AGREEMENTS, WINDOW> {
        &mut self.0
    }
}

impl<
    'id,
    P: PortBase<'id>,
    const CLIENTS: usize,
    const STATION_GROUPS: usize,
    const STATION_AGREEMENTS: usize,
    const GROUPS: usize,
    const AGREEMENTS: usize,
    const WINDOW: usize,
> Has<Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW>>
    for Both<'id, P, CLIENTS, STATION_GROUPS, STATION_AGREEMENTS, GROUPS, AGREEMENTS, WINDOW>
{
    fn part(&self) -> &Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW> {
        &self.1
    }

    fn part_mut(&mut self) -> &mut Part<'id, P, AccessPoint, CLIENTS, 0, AGREEMENTS, WINDOW> {
        &mut self.1
    }
}

impl<
    'id,
    P: PortBase<'id>,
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
    ) -> Links<'_, 'id, I, P::Caps, COUNT, GROUPS, AGREEMENTS, WINDOW> {
        let Self {
            own,
            data,
            plane,
            keys,
            groups,
            agreements,
            ..
        } = self;
        Links {
            senders: Senders {
                at: At {
                    own: *own,
                    data: *data,
                },
                plane,
                keys,
                groups,
            },
            agreements,
        }
    }

    /// Its own address, while its data flows.
    pub(super) const fn flows_at(&self) -> At {
        At {
            own: self.own,
            data: self.data,
        }
    }

    /// The peer whose frame from `transmitter` to `receiver` is, and whether its link
    /// carries; `None` for one of no link of the interface.
    fn sender<const PEERS: usize>(
        &self,
        receiver: Eui48,
        transmitter: Eui48,
    ) -> Option<(Peer<PEERS>, Carrying)> {
        if !self.flows_at().addressed::<I>(receiver) {
            return None;
        }
        let (peer, _) = self.plane.at(transmitter)?;
        let carrying = self.plane.linked(peer)?.kept.carriage.is();
        Some((peer.peer(), carrying))
    }

    /// Since when the oldest hole of its agreements is open, while its data flows. An
    /// agreement of a stopped one stands in the port until the radio's stop and orders nothing:
    /// it has no hole to give up, no time to run out and nobody to reply to.
    fn hole(&self) -> Option<Instant> {
        self.agreements
            .hole()
            .filter(|_| self.data == Data::Flowing)
    }

    /// The first deadline of its agreements, while its data flows.
    fn deadline(&self) -> Option<Instant> {
        self.agreements
            .deadline()
            .filter(|_| self.data == Data::Flowing)
    }

    /// The oldest hole of its agreements gives way.
    fn hole_gives_way(&mut self, now: Instant) {
        self.agreements.hole_gives_way(now, &mut ());
    }

    /// A round began: its agreements' waits, while its data flows.
    fn tick<N, C, const PEERS: usize>(&mut self, section: &mut Section<'_, '_, 'id, P, N, C, PEERS>)
    where
        P: DataPlanePort<'id>,
        C: Told<'id>,
    {
        if self.data == Data::Flowing {
            self.links().tick(section);
        }
    }

    /// Whether `peer` listens; a peer without a link does.
    pub(super) fn sleep(&self, peer: PeerOf<I, COUNT>) -> Sleep {
        self.plane
            .linked(peer)
            .map_or(Sleep::Awake, |linked| linked.kept.sleep)
    }

    /// Whether a client whose data goes sleeps.
    fn sleeper(&self) -> Sleeper {
        let sleeps = PeerOf::every()
            .filter_map(|peer| self.plane.linked(peer))
            .any(|linked| {
                linked.kept.carriage == Carriage::Carrying && linked.kept.sleep != Sleep::Awake
            });
        if sleeps { Sleeper::One } else { Sleeper::None }
    }

    /// The poll of `peer`, which sleeps, is `next`; of one that listens nothing changes.
    fn poll_is(&mut self, peer: PeerOf<I, COUNT>, next: Retrieval) {
        if let Some(linked) = self.plane.linked_mut(peer)
            && let Sleep::Asleep { poll, .. } = &mut linked.kept.sleep
        {
            *poll = next;
        }
    }

    /// The MSDU of `tid` left: a poll that it answered is over.
    fn answered(&mut self, peer: PeerOf<I, COUNT>, tid: WmmUserPriority) {
        if let Some(linked) = self.plane.linked_mut(peer)
            && let Sleep::Asleep { poll, .. } = &mut linked.kept.sleep
            && *poll == Retrieval::Sent(tid)
        {
            *poll = Retrieval::Nothing;
        }
    }

    /// A chain of `peer` was delivered. While its poll is owed an answer that chain is from before
    /// the client slept: it takes it for the answer, and dozes when no more was said to wait. So
    /// the poll is over: an MSDU that went now would go to nobody, through its whole plan. If the
    /// client had heard it before it polled, it polls again at the next beacon.
    fn answered_by_another(&mut self, peer: PeerOf<I, COUNT>) {
        if let Some(linked) = self.plane.linked_mut(peer)
            && let Sleep::Asleep { poll, .. } = &mut linked.kept.sleep
            && *poll == Retrieval::Owed
        {
            *poll = Retrieval::Nothing;
        }
    }

    /// What a settlement of `queue` reads of its link, when `record` is of it
    /// ([`DataPlane::current`]). A client that sleeps was sent the answer to its poll, which it
    /// listens for, or a chain that it fell asleep under.
    fn current(&self, queue: QueueOf<I, COUNT>, record: &Frame) -> Option<Holds> {
        let holds = self.plane.current(queue.peer(), record)?;
        let miss = match self.sleep(queue.peer()) {
            Sleep::Asleep { poll, .. } if poll != Retrieval::Sent(queue.tid()) => Miss::Excused,
            Sleep::Awake | Sleep::Asleep { .. } => Miss::Counts,
        };
        Some(Holds { miss, ..holds })
    }

    /// `peer` polled at `now`: one MSDU is owed, when it sleeps, its link carries and no other
    /// is on its way.
    pub(super) fn polled(&mut self, peer: PeerOf<I, COUNT>, now: Instant) {
        if let Some(linked) = self.plane.linked_mut(peer)
            && linked.kept.carriage == Carriage::Carrying
            && let Sleep::Asleep {
                poll: poll @ Retrieval::Nothing,
                ..
            } = &mut linked.kept.sleep
        {
            *poll = Retrieval::Owed;
            linked.goes_from(now);
        }
    }

    /// Since when `peer`'s data waits.
    fn waits_since(&self, peer: PeerOf<I, COUNT>) -> Option<Instant> {
        let kept = &self.plane.linked(peer)?.kept;
        match (kept.carriage, kept.sleep) {
            (Carriage::Held { since }, Sleep::Awake) => Some(since),
            (Carriage::Held { since }, Sleep::Asleep { since: slept, .. }) => {
                Some(since.min(slept))
            }
            (Carriage::Carrying, Sleep::Asleep { since, .. }) => Some(since),
            (Carriage::Carrying, Sleep::Awake) => None,
        }
    }

    /// What of `peer`'s data goes: nothing without a link, of one that is held, or while a
    /// write of its key waits for the air.
    fn goes(&self, peer: PeerOf<I, COUNT>) -> Goes {
        let Some(linked) = self.plane.linked(peer) else {
            return Goes::Nothing;
        };
        if linked.kept.carriage != Carriage::Carrying
            || peer.index().entry(&self.keys).is() == KeyIs::Writing
        {
            return Goes::Nothing;
        }
        match linked.kept.sleep {
            Sleep::Awake => Goes::All,
            Sleep::Asleep { poll, .. } => match poll {
                Retrieval::Nothing => Goes::Nothing,
                Retrieval::Owed => Goes::Next,
                Retrieval::Sent(tid) => Goes::Again(tid),
            },
        }
    }

    /// Whether `queue`'s intake waits for a number the controller names.
    fn named(&self, queue: QueueOf<I, COUNT>) -> bool {
        let linked = self.plane.linked(queue.peer());
        linked.is_some_and(|linked| linked.kept.hold.tid() == Some(queue.tid()))
    }

    /// Whether `queue` is one that buffers are granted for: its TID is not named, a
    /// protected link has its key, and no answer to its client's poll is on its way.
    fn takes_grants(&self, queue: QueueOf<I, COUNT>) -> bool {
        let peer = queue.peer();
        // A TID that is named is lent nothing: its list empties.
        let keyed = self.plane.link_of(peer).is_some_and(|link| {
            link.header.protection() != LinkProtection::Ccmp
                || peer.index().entry(&self.keys).is() == KeyIs::Installed
        });
        !self.named(queue) && keyed && !matches!(self.goes(peer), Goes::Again(_))
    }

    /// What `peer` is owed next: a reply of a receive agreement, or a BlockAckReq. Nothing while
    /// its link is held, its key is being written or the client sleeps: what the interface writes
    /// rests with the link. A link that protects its management frames has a key for a reply, or it
    /// waits for one.
    fn owes(&self, peer: PeerOf<I, COUNT>) -> Option<Owed> {
        let link = self.plane.link_of(peer)?;
        if self.goes(peer) != Goes::All {
            return None;
        }
        let sealed = link.management == FrameProtection::Unprotected
            || peer.index().entry(&self.keys).is() == KeyIs::Installed;
        let mut replies = self.agreements.replies(peer.index());
        if let Some((lane, reply)) = replies.next().filter(|_| sealed) {
            return Some(Owed::Reply(lane.tid, reply));
        }
        WmmUserPriority::ALL.into_iter().find_map(|tid| {
            let head = self.plane.bar_owed(peer.queue(tid))?;
            Some(Owed::Request(tid, head))
        })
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
        if self.data != Data::Flowing || own_now(port, I::ROLE, |now| now.laid.get() != 0) {
            return;
        }
        let last = self.served.index().get();
        let behind = PeerOf::every().filter(|peer| peer.index().get() > last);
        let before = PeerOf::every().filter(|peer| peer.index().get() <= last);
        let next = behind
            .chain(before)
            .find_map(|peer| Some((peer, self.owes(peer)?)));
        let Some((peer, owed)) = next else {
            return;
        };
        let key = peer.index().slot(&mut self.keys);
        let key = (key.at(), key.transmit());
        let written = self
            .plane
            .linked_mut(peer)
            .map(|linked| linked.write_own::<I, _, _, _, _>(port, &owed, now, key));
        // What was not written is owed still, and is tried with the next intake.
        if written != Some(Ok(())) {
            return;
        }
        self.served = peer;
        match owed {
            Owed::Reply(tid, _) => self.agreements.sent(RxLane {
                peer: peer.index(),
                tid,
            }),
            Owed::Request(tid, _) => self.plane.bar_written(peer.queue(tid)),
        }
    }

    /// Publish what the interface wrote itself, one frame at most, when its hardware queue is free.
    fn publish_own<R, D, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
        &mut self,
        port: &mut P,
        gate: &OpenGate<'_, 'id>,
        starting: &mut Starting<'_, R, D>,
    ) -> Publishing
    where
        P: EnginePort<'id, PEERS, BYTES, FRAMES>,
        R: PlanRates<'id, P::Caps, PEERS>,
        D: BackoffSource,
    {
        let waits = |category: &WmmAccessCategory| {
            port.air(*category) == HardwareIs::Free
                && port.queue(TxList::Own(I::ROLE, *category)).waiting().get() != 0
        };
        let Some(category) = WmmAccessCategory::ALL.into_iter().find(waits) else {
            return Publishing::Nothing;
        };
        let now = |peer: PeerOf<I, COUNT>| match self.goes(peer) {
            Goes::All => PeerNow::Goes(peer.index().entry(&self.keys).installed()),
            // A sleeper's poll brings it data alone.
            Goes::Nothing | Goes::Next | Goes::Again(_) | Goes::Ahead | Goes::First => {
                PeerNow::Rests
            }
        };
        match self.plane.attempt_own(port, gate, category, now, starting) {
            Tried::Attempt(Attempt::Went) => Publishing::Went,
            Tried::Attempt(Attempt::Busy | Attempt::Waits | Attempt::Dropped) => {
                Publishing::Nothing
            }
            Tried::Dropped(record, fate) => {
                self.own_left(&record, fate);
                Publishing::Dropped
            }
        }
    }

    /// The plan of the peer that `record`, which the interface wrote, is for, while its link
    /// holds.
    fn own_plan<const PEERS: usize>(&self, record: &Frame) -> Option<PpduPlan<PEERS>> {
        let (peer, _) = self.plane.of_serial(record.link)?;
        Some(own::plan(peer))
    }

    /// A chain of what the interface wrote itself ended.
    fn own_ended(&mut self, ended: &OwnEnded) {
        self.plane.contended(ended.category, ended.window());
        if let Came::Left(record, fate) = &ended.came {
            self.own_left(record, *fate);
        }
    }

    /// A frame that the interface wrote itself left the port. What came to nobody is owed again
    /// while its link holds, but an answer: who asked asks again.
    fn own_left(&mut self, record: &Frame, fate: Fate) {
        let Some((peer, _)) = self.plane.of_serial(record.link) else {
            return;
        };
        match (record.what, fate) {
            (What::Own(OwnKind::Delba(tid), _), Fate::Unsent) => {
                self.agreements.unsent_delba(RxLane {
                    peer: peer.index(),
                    tid,
                });
            }
            (What::Own(OwnKind::Request(tid), _), fate) => {
                self.plane.request_ended(peer.queue(tid), fate);
            }
            (What::Own(OwnKind::Delba(_) | OwnKind::Response, _) | What::Msdu(_), _) => {}
        }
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
        if self.data != Data::Flowing
            || peer.index().entry(&self.keys).is() != KeyIs::Writing
            || !quiet(port, peer.peer())
            // Whoever it is for: it is one frame.
            || own_now(port, I::ROLE, |now| now.out.get() != 0)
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
        // What the interface wrote itself for the peer goes on as its data does: of it management
        // frames alone are sealed.
        let Some(serial) = self.plane.linked(peer).map(Linked::serial) else {
            return;
        };
        let key = peer.index().slot(&mut self.keys);
        let sealed = TxList::Own(I::ROLE, WmmAccessCategory::Voice);
        port.rewrite(sealed, |record, waiting| {
            if record.link == serial
                && record.number != PacketNumberOf::Nobody
                && let Waiting::Mpdu(mpdu) = waiting
                && let KeyAir::Quiet(Some(numbers)) = key.air()
                // Without a number it stays under the old key, and does not go.
                && let Ok(drawn) = numbers.draw(CcmpKeyId::PAIRWISE)
            {
                own::renumber(record, mpdu, drawn);
            }
        });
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
        if self.data != Data::Flowing {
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
            let now = port.queue(peer.queue(tid).id().list());
            if now.laid.get() != 0 || now.lent.get() != 0 {
                continue;
            }
            let number = linked.numbers.next(tid);
            linked.kept.hold = Hold::Named(tid, number);
            told.tid_named(peer.peer::<PEERS>(), tid, number);
        }
    }
}

/// Whether of a list of what the interface of `role` wrote itself `is` holds.
fn own_now<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    port: &P,
    role: VifRole,
    is: impl Fn(QueueNow<FRAMES>) -> bool,
) -> bool
where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    TxList::own(role).any(|list| is(port.queue(list)))
}

/// What is lent for `peer` is nobody's: each buffer is free as it comes back.
pub(super) fn disown<'id, P, const PEERS: usize, const BYTES: usize, const FRAMES: usize>(
    peer: Peer<PEERS>,
    port: &mut P,
) where
    P: EngineTx<'id, PEERS, BYTES, FRAMES>,
{
    for tid in WmmUserPriority::ALL {
        port.disown(QueueId::new(peer, tid).list());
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
        .all(|tid| port.queue(QueueId::new(peer, tid).list()).out.get() == 0)
}
