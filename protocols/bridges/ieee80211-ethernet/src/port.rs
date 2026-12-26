//! The network's end: the engine, as a port that lends its buffers.

use core::mem::MaybeUninit;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{QueueNotify, WakingSpscReceiver, WakingSpscSender};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_bounded::{Index, Length};
use oer_protocols_ieee802_wire::ethernet::HEADER_LEN;
use oer_protocols_ieee802_wire::{Eui48, Eui48Kind};
use oer_protocols_ieee80211_contracts_lower_mac::FrameRoom;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::lent::{LentData, NextMsdu};
use oer_protocols_ieee80211_core_datapath::network;
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, CopyReason, EthernetFrame, EthernetFrameView, FrameLengthError, FramePort,
    FrameSource, Holding, Keep, Lent, LinkSnapshot, LinkState, More, PortWakes, Priorities,
    Priority, Reaches, Slot, Taken, Way,
};
use oer_protocols_network_wire::ip::Dscp;

use crate::lanes::{Down, Interface, Marking, PRIORITIES, Peers, Station, Unheard, at};
use crate::qos;

/// The reading ends of the two lanes that go down: the words in their order, and the units.
type Downward<
    'p,
    B,
    L,
    const PEERS: usize,
    const MSDU: usize,
    const UNITS: usize,
    const LANE: usize,
    N,
    M,
> = (
    WakingSpscReceiver<'p, Down<B, PEERS, MSDU>, LANE, M, Unheard>,
    WakingSpscReceiver<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
);

/// A peer's link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Link {
    station: Station,
    /// Its number among the changes that this end read: another link of the peer has another.
    number: u32,
}

/// A buffer that came, with the link that its peer had then.
struct Came<B, const PEERS: usize, const MSDU: usize> {
    grant: network::Grant<B, PEERS, MSDU>,
    link: Option<Link>,
}

/// What is read next.
enum Front<L, const PEERS: usize> {
    /// What the lane has.
    Lane,
    /// The MSDU of this unit at `next`. What came behind the unit is in the lane still.
    Unit {
        data: LentData<L, PEERS>,
        next: NextMsdu,
    },
}

impl<L, const PEERS: usize> Front<L, PEERS> {
    const fn is_lane(&self) -> bool {
        matches!(self, Self::Lane)
    }
}

/// Whether the link of the interface changed since the network registered last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Links {
    AsSeen,
    Changed,
}

/// The network's end of an interface's [`Lanes`](crate::Lanes), its port.
///
/// **What is out of the lane.** A buffer that a frame is written in is answered in the call that
/// lends it. One that lay before a received frame is kept here, a part of the lane, until
/// [`FramePort::lend`] comes to it; so a future of the network's that is dropped at a wait has
/// none. A network that stops for good leaves its port to [`Self::poll_unused`].
pub struct Port<
    'p,
    B,
    L,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N,
    M,
> {
    lane: WakingSpscReceiver<'p, Down<B, PEERS, MSDU>, LANE, M, Unheard>,
    answers: WakingSpscSender<'p, network::Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    units: WakingSpscReceiver<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
    marks: Marking,
    marked: &'p N,
    interface: Interface,
    links: [Option<Link>; PEERS],
    /// The changes of links that this end read.
    changes: u32,
    seen: Links,
    /// What the engine was told of and lent no buffer for since, by priority.
    raised: [Peers; PRIORITIES],
    /// The buffers that lay in the lane before [`Self::front`], and are not lent on yet.
    came: heapless::Deque<Came<B, PEERS, MSDU>, BUFFERS>,
    front: Front<L, PEERS>,
}

impl<
    'p,
    B,
    L,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N,
    M,
> Port<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>
{
    /// The end, made in `place`, where it stays.
    pub(crate) fn place(
        place: &'p mut MaybeUninit<Self>,
        (lane, units): Downward<'p, B, L, PEERS, MSDU, UNITS, LANE, N, M>,
        answers: WakingSpscSender<'p, network::Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
        (marks, marked): (Marking, &'p N),
        interface: Interface,
    ) -> &'p mut Self {
        place.write(Self {
            lane,
            answers,
            units,
            marks,
            marked,
            interface,
            links: [None; PEERS],
            changes: 0,
            seen: Links::AsSeen,
            raised: [Peers::NONE; PRIORITIES],
            came: heapless::Deque::new(),
            front: Front::Lane,
        })
    }

    /// Whom a link to `station` reaches.
    fn reaches(&self, station: Eui48) -> Reaches {
        match (self.interface, station.kind()) {
            (Interface::Station, _) => Reaches::Everyone,
            (Interface::AccessPoint, Eui48Kind::Individual(_)) => Reaches::Station(station),
            (Interface::AccessPoint, Eui48Kind::Group(_)) => Reaches::Groups,
        }
    }

    /// The link that the interface is up with: a station's access point, an access point's group.
    fn bearer(&self) -> Option<Link> {
        self.links.iter().flatten().copied().find(|link| {
            matches!(
                self.reaches(link.station.address),
                Reaches::Everyone | Reaches::Groups
            )
        })
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
> Port<'_, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>
{
    /// Take from the lane up to the next unit, which is read next.
    fn pull(&mut self) {
        while self.front.is_lane() {
            match self.lane.try_receive() {
                None => return,
                Some(Down::Link { peer, to }) => self.linked(peer, to),
                Some(Down::Grant(grant)) => {
                    let link = grant.peer().index().read(&self.links);
                    self.keep(Came { grant, link });
                }
                Some(Down::Unit) => {
                    // It lay there before its word did.
                    let Some(data) = self.units.try_receive() else {
                        continue;
                    };
                    self.front = Front::Unit {
                        data,
                        next: NextMsdu::FIRST,
                    };
                }
            }
        }
    }

    /// A buffer came: it is answered in its turn, behind those before it.
    fn keep(&mut self, came: Came<B, PEERS, MSDU>) {
        if let Err(came) = self.came.push_back(came) {
            self.unused(came.grant);
        }
    }

    /// The link of `peer` is to `station` from here on.
    fn linked(&mut self, peer: Peer<PEERS>, station: Option<Station>) {
        self.changes = self.changes.wrapping_add(1);
        let number = self.changes;
        *peer.index().slot(&mut self.links) = station.map(|station| Link { station, number });
        let this = Peers::one(peer);
        for raised in &mut self.raised {
            *raised = raised.without(this);
        }
        // What waited for a link that ended has no way now, and is told so by the next turn.
        self.seen = Links::Changed;
        self.marks.read.raise(this);
        self.marked.notify();
    }

    /// Give a buffer back in which nothing was written.
    fn unused(&self, grant: network::Grant<B, PEERS, MSDU>) {
        self.answer(grant.unused());
        self.answers.flush();
    }

    /// Answer: there is a cell for each buffer that is out.
    fn answer(&self, answer: network::Answer<B, PEERS, MSDU>) {
        let _sent = self.answers.try_send_held(answer);
    }

    /// For a composition whose network has stopped while its radio runs: let go of all that came,
    /// and hear of what comes. A buffer that nobody gives back holds the radio's retirement.
    pub fn poll_unused(&mut self, cx: &mut Context<'_>) -> Poll<core::convert::Infallible> {
        loop {
            while let Some(came) = self.came.pop_front() {
                self.unused(came.grant);
            }
            self.front = Front::Lane;
            if self.lane.poll_ready(cx).is_pending() {
                return Poll::Pending;
            }
            self.pull();
        }
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
> FramePort for Port<'_, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>
{
    fn priority(dscp: Dscp) -> Priority {
        qos::priority(qos::station_user_priority(dscp))
    }

    fn raise(&mut self, destination: Eui48, priority: Priority) -> Way {
        let link = Peer::<PEERS>::every().find_map(|peer| {
            let reaches = self.reaches(peer.index().read(&self.links)?.station.address);
            reaches.has(destination).then_some((peer, reaches))
        });
        let Some((peer, reaches)) = link else {
            return match (self.interface, destination.kind()) {
                (Interface::AccessPoint, Eui48Kind::Individual(_)) => Way::Nowhere,
                (Interface::AccessPoint, Eui48Kind::Group(_)) | (Interface::Station, _) => {
                    Way::Later
                }
            };
        };
        let of = Index::of_number(U32::<3>::field::<0>(priority.number().get().into()));
        let raised = of.slot(&mut self.raised);
        if !raised.has(peer) {
            let this = Peers::one(peer);
            *raised = raised.and(this);
            of.entry(&self.marks.waits).raise(this);
            self.marked.notify();
        }
        Way::Raised(Asked {
            reaches,
            priorities: Priorities::NONE.with(priority),
        })
    }

    fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        loop {
            if self.came.is_empty() {
                self.pull();
            }
            let Some(Came { mut grant, link }) = self.came.pop_front() else {
                return Lent::None;
            };
            let index = grant.peer().index();
            let Some(now) = index.read(&self.links).filter(|now| link == Some(*now)) else {
                // The link ended that it was lent for.
                self.unused(grant);
                continue;
            };
            let (this, asked) = (Peers::one(grant.peer()), grant.priorities());
            let of = Asked {
                reaches: self.reaches(now.station.address),
                priorities: qos::priorities(grant.priorities()),
            };
            // The buffer cleared the engine's bits, and "more" sets them again.
            for priority in asked.each() {
                let raised = at(priority).slot(&mut self.raised);
                *raised = raised.without(this);
            }
            match write(of, &mut Slot::new(grant.frame(), None)) {
                Answer::Unused => self.unused(grant),
                Answer::Written { frame, more } => {
                    let more = match more {
                        More::Yes => {
                            for priority in asked.each() {
                                let raised = at(priority).slot(&mut self.raised);
                                *raised = raised.and(this);
                            }
                            network::More::Yes
                        }
                        More::No => network::More::No,
                    };
                    let payload = Length::clamped(frame.octets().saturating_sub(HEADER_LEN));
                    self.answer(grant.written(payload, more));
                }
            }
            return Lent::One;
        }
    }

    /// A frame to a group goes over the group's link, which never sleeps.
    fn sleeps(&self, station: Eui48) -> Duration {
        let links = self.links.iter().flatten();
        let mut to_it = links.filter(|link| self.reaches(link.station.address).has(station));
        to_it
            .next()
            .map_or(Duration::ZERO, |link| link.station.sleeps)
    }

    fn flush(&mut self) {
        self.answers.flush();
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
> PortWakes for Port<'_, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>
{
    fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.lane.poll_ready(cx).is_ready() {
            // The links that came are those that the next turn asks for.
            self.pull();
        }
        let links = core::mem::replace(&mut self.seen, Links::AsSeen);
        if links == Links::Changed || !self.front.is_lane() || !self.came.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
> FrameSource for Port<'_, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>
{
    type Held = Kept<L, PEERS>;

    fn take_frame(
        &mut self,
        read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<Self::Held> {
        loop {
            self.pull();
            let Front::Unit { data, next } = core::mem::replace(&mut self.front, Front::Lane)
            else {
                return Taken::Empty;
            };
            let Some((msdu, behind)) = data.msdu(next) else {
                continue;
            };
            if data.msdu(behind).is_some() {
                read(view(msdu), Holding::Copied(CopyReason::Format));
                self.front = Front::Unit { data, next: behind };
                return Taken::Read;
            }
            // The last of several has the unit to itself, and is not the first, which
            // whoever keeps the unit reads.
            if next != NextMsdu::FIRST {
                read(view(msdu), Holding::Copied(CopyReason::Format));
                return Taken::Read;
            }
            return match read(view(msdu), Holding::Lendable) {
                Keep::Drop => Taken::Read,
                Keep::Keep => Taken::Kept(Kept(data)),
            };
        }
    }

    fn link(&self) -> LinkSnapshot {
        match self.bearer() {
            None => LinkSnapshot::DOWN,
            Some(link) => LinkSnapshot {
                state: LinkState::Up,
                epoch: u64::from(link.number),
            },
        }
    }
}

const fn view(msdu: MsduParts<'_>) -> EthernetFrameView<'_> {
    EthernetFrameView {
        destination: msdu.destination,
        source: msdu.source,
        ether_type: msdu.ether_type,
        payload: msdu.payload,
    }
}

/// A received unit of one MSDU that its reader keeps: dropped, it goes home to the radio.
#[derive(Debug)]
pub struct Kept<L, const PEERS: usize>(LentData<L, PEERS>);

impl<L: AsRef<[u8]>, const PEERS: usize> EthernetFrame for Kept<L, PEERS> {
    fn view(&mut self) -> Result<EthernetFrameView<'_>, FrameLengthError> {
        match self.0.msdu(NextMsdu::FIRST) {
            Some((msdu, _)) => Ok(view(msdu)),
            None => Err(FrameLengthError::OutsideStorage),
        }
    }
}
