//! The network's end: the engine, as a port that lends its buffers.

use core::marker::PhantomData;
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
use oer_protocols_ieee80211_core_datapath::names::group;
use oer_protocols_ieee80211_core_datapath::network::{self, Partial, Stands};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_network_contracts_ethernet::{
    Answer, Asked, Bringer, CopiedFrame, CopyPlace, CopyReason, EthernetFrame, EthernetFrameView,
    FrameLengthError, FramePort, FrameSource, Holding, Keep, Lent, LinkSnapshot, LinkState, More,
    PortWakes, Priorities, Priority, Reaches, Slot, Taken, Way,
};
use oer_protocols_network_wire::ip::Dscp;

use crate::lanes::{Down, Interface, Marking, PRIORITIES, Peers, Said, Station, Unheard, at};
use crate::qos;

/// The reading ends of what comes from the radio: the words in their order, the units, and the places that come
/// home empty.
type FromRadio<
    'p,
    B,
    L,
    C,
    const PEERS: usize,
    const MSDU: usize,
    const UNITS: usize,
    const COPIES: usize,
    const LANE: usize,
    N,
    M,
> = (
    WakingSpscReceiver<'p, Down<B, C, PEERS, MSDU>, LANE, M, Unheard>,
    WakingSpscReceiver<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
    WakingSpscReceiver<'p, C, COPIES, M, Unheard>,
);

/// The writing ends of what goes to it: the answers, and places to copy into.
type ToRadio<
    'p,
    B,
    C,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const COPIES: usize,
    N,
> = (
    WakingSpscSender<'p, network::Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    WakingSpscSender<'p, C, COPIES, N, Unheard>,
);

/// A peer's link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Link {
    station: Station,
    /// Its number among the changes that this end read: another link of the peer has another.
    number: u32,
}

impl Interface {
    /// Whom a link to `station` reaches.
    #[optimize(speed)] fn reaches(self, station: Eui48) -> Reaches {
        match (self, station.kind()) {
            (Self::Station, _) => Reaches::Everyone,
            (Self::AccessPoint, Eui48Kind::Individual(_)) => Reaches::Station(station),
            (Self::AccessPoint, Eui48Kind::Group(_)) => Reaches::Groups,
        }
    }
}

/// A buffer that came, with the number of the link that its peer had then ([`Link::number`]).
struct Came<B, const PEERS: usize, const MSDU: usize> {
    grant: network::Grant<B, PEERS, MSDU>,
    link: Option<u32>,
}

/// What is read next.
enum Front<C> {
    /// What the lane has.
    Lane,
    /// The MSDU at this place of the unit that is next of [`Port::units`], where it stays until the last of it
    /// was read. What came behind the unit is in the lane still.
    Unit(NextMsdu),
    /// This frame, which was copied.
    Copied(CopiedFrame<C>),
}

/// What was read of the unit that is next.
enum Went<F> {
    /// Nothing: it has no such MSDU, and here is who would have read it.
    Nothing(F),
    /// An MSDU, and this one lies behind it.
    Before(NextMsdu),
    /// Its last one, and what becomes of the unit.
    Last(Keep),
}

/// Whether the radio gets places to copy into.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Giving {
    Goes,
    /// It was told that it gets none any more.
    Closed,
}

impl<C> Front<C> {
    #[optimize(speed)] const fn is_lane(&self) -> bool {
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
/// none. Who takes it down asks [`FrameSource::poll_home`].
pub struct Port<
    'p,
    B,
    L,
    C,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const COPIES: usize,
    const LANE: usize,
    N,
    M,
    H,
> {
    lane: WakingSpscReceiver<'p, Down<B, C, PEERS, MSDU>, LANE, M, Unheard>,
    answers: WakingSpscSender<'p, network::Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    units: WakingSpscReceiver<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
    empty: WakingSpscReceiver<'p, C, COPIES, M, Unheard>,
    places: WakingSpscSender<'p, C, COPIES, N, Unheard>,
    giving: Giving,
    /// The places that were given and did not come home.
    out: usize,
    marks: Marking<'p>,
    marked: &'p N,
    interface: Interface,
    links: &'p mut [Option<Link>; PEERS],
    /// The changes of links that this end read.
    changes: u32,
    seen: Links,
    /// What the engine was told of and lent no buffer for since, by priority.
    raised: [Peers; PRIORITIES],
    /// The buffers that lay in the lane before [`Self::front`], and are not lent on yet.
    came: heapless::Deque<Came<B, PEERS, MSDU>, BUFFERS>,
    front: Front<C>,
    /// One that stands below the data's level crosses to no other hart.
    stands: PhantomData<H>,
}

impl<
    'p,
    B,
    L,
    C,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const COPIES: usize,
    const LANE: usize,
    N,
    M,
    H: Stands,
> Port<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    /// The end, made in `place`, where it stays.
    pub(crate) fn place(
        place: &'p mut MaybeUninit<Self>,
        (lane, units, empty): FromRadio<'p, B, L, C, PEERS, MSDU, UNITS, COPIES, LANE, N, M>,
        (answers, places): ToRadio<'p, B, C, PEERS, MSDU, BUFFERS, COPIES, N>,
        (marks, marked): (Marking<'p>, &'p N),
        (interface, links): (Interface, &'p mut [Option<Link>; PEERS]),
    ) -> &'p mut Self {
        place.write(Self {
            lane,
            answers,
            units,
            empty,
            places,
            giving: Giving::Goes,
            out: 0,
            marks,
            marked,
            interface,
            links,
            changes: 0,
            seen: Links::AsSeen,
            raised: [Peers::NONE; PRIORITIES],
            came: heapless::Deque::new(),
            front: Front::Lane,
            stands: PhantomData,
        })
    }

    /// The link that the interface is up with: a station's access point, an access point's group.
    #[optimize(speed)] fn bearer(&self) -> Option<Link> {
        match self.interface {
            Interface::Station => self.links.iter().flatten().next().copied(),
            Interface::AccessPoint => group::<PEERS>().index().read(self.links),
        }
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    C: CopyPlace,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const COPIES: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
    H: Stands,
> Port<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    /// Take from the lane up to the next unit, which is read next, and no more buffers than there is room for.
    #[optimize(speed)] fn pull(&mut self) {
        while self.front.is_lane() && !self.came.is_full() {
            match self.lane.try_receive() {
                None => {
                    // The network has read all there is: the radio is told of the cells once, for
                    // each telling is a round of its engine, which brings as many units as there
                    // are cells.
                    self.units.tell_room();
                    return;
                }
                Some(Down::Link { peer, to }) => self.linked(peer, to),
                Some(Down::Grant(grant)) => {
                    let link = grant
                        .peer()
                        .index()
                        .read(self.links)
                        .map(|link| link.number);
                    self.keep(Came { grant, link });
                }
                // It lay there before its word did: `UnitCell` alone writes the two.
                Some(Down::Unit) => self.front = Front::Unit(NextMsdu::FIRST),
                Some(Down::Copy(frame)) => self.front = Front::Copied(frame),
                Some(Down::Gone) => self.close(),
            }
        }
    }

    /// A buffer came: it is answered in its turn, behind those before it.
    #[optimize(speed)] fn keep(&mut self, came: Came<B, PEERS, MSDU>) {
        if let Err(came) = self.came.push_back(came)
            // `pull` takes none from the lane while there is no room for it here.
            && let Some(cell) = self.answers.try_reserve()
        {
            cell.send(came.grant.unused());
        }
    }

    /// The link of `peer` is to `station` from here on.
    fn linked(&mut self, peer: Peer<PEERS>, station: Option<Station>) {
        self.changes = self.changes.wrapping_add(1);
        let number = self.changes;
        *peer.index().slot(self.links) = station.map(|station| Link { station, number });
        let this = Peers::one(peer);
        for raised in &mut self.raised {
            *raised = raised.without(this);
        }
        // What waited for a link that ended has no way now, and is told so by the next turn.
        self.seen = Links::Changed;
        self.marks.read.raise(this);
        self.marks.told(self.marked);
    }

    /// Tell the radio that it gets no more places to copy into, once.
    fn close(&mut self) {
        if self.giving == Giving::Goes {
            self.giving = Giving::Closed;
            self.marks.closed.raise(Said::It);
            self.marks.told(self.marked);
        }
    }

    /// The next place that came home empty.
    #[optimize(speed)] fn returned(&mut self) -> Option<C> {
        let place = self.empty.try_receive()?;
        self.out = self.out.saturating_sub(1);
        Some(place)
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    C: CopyPlace,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const COPIES: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
    H: Stands,
> FramePort for Port<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    /// The peers of an access point, but for the group; a station has its one link.
    const STATIONS: usize = PEERS.saturating_sub(1);

    #[optimize(speed)] fn priority(dscp: Dscp) -> Priority {
        qos::priority(qos::station_user_priority(dscp))
    }

    #[optimize(speed)] fn raise(&mut self, destination: Eui48, priority: Priority) -> Way {
        let link = Peer::<PEERS>::every().find_map(|peer| {
            let reaches = self
                .interface
                .reaches(peer.index().read(self.links)?.station.address);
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
            self.marks.told(self.marked);
        }
        Way::Raised(Asked {
            reaches,
            priorities: Priorities::NONE.with(priority),
        })
    }

    #[optimize(speed)] fn lend(&mut self, write: impl FnOnce(Asked, &mut Slot<'_>) -> Answer) -> Lent {
        loop {
            if self.came.is_empty() {
                self.pull();
            }
            // The cell of its answer first: there is one for each buffer that is out, and without one it stays.
            let Self {
                answers,
                came,
                links,
                raised,
                interface,
                ..
            } = self;
            let Some(cell) = answers.try_reserve() else {
                return Lent::None;
            };
            let Some(Came { mut grant, link }) = came.pop_front() else {
                return Lent::None;
            };
            let index = grant.peer().index();
            let Some(now) = index.read(links).filter(|now| link == Some(now.number)) else {
                // The link ended that it was lent for.
                cell.send(grant.unused());
                continue;
            };
            let (this, asked) = (Peers::one(grant.peer()), grant.priorities());
            let of = Asked {
                reaches: interface.reaches(now.station.address),
                priorities: qos::priorities(grant.priorities()),
            };
            // The buffer cleared the engine's bits, and "more" sets them again.
            for priority in asked.each() {
                let raised = at(priority).slot(raised);
                *raised = raised.without(this);
            }
            match write(of, &mut Slot::new(grant.frame())) {
                Answer::Unused => cell.send_held(grant.unused()),
                Answer::Written { frame, more } => {
                    if more != More::NONE {
                        for priority in asked.each() {
                            let raised = at(priority).slot(raised);
                            *raised = raised.and(this);
                        }
                    }
                    let more = network::More::of(more.frames());
                    let payload = Length::clamped(frame.octets().saturating_sub(HEADER_LEN));
                    cell.send_held(grant.written(payload, more));
                }
            }
            return Lent::One;
        }
    }

    /// A frame to a group goes over the group's link, which never sleeps.
    fn sleeps(&self, station: Eui48) -> Duration {
        let links = self.links.iter().flatten();
        let mut to_it =
            links.filter(|link| self.interface.reaches(link.station.address).has(station));
        to_it
            .next()
            .map_or(Duration::ZERO, |link| link.station.sleeps)
    }

    #[optimize(speed)] fn flush(&mut self) {
        self.answers.flush();
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    C: CopyPlace,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const COPIES: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
    H: Stands,
> PortWakes for Port<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    #[optimize(speed)] fn register(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.lane.poll_ready(cx).is_ready() {
            // The links that came are those that the next turn asks for.
            self.pull();
        }
        let returned = self.empty.poll_ready(cx).is_ready();
        let links = core::mem::replace(&mut self.seen, Links::AsSeen);
        if returned || links == Links::Changed || !self.front.is_lane() || !self.came.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl<
    B: FrameRoom,
    L: AsRef<[u8]>,
    C: CopyPlace,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const COPIES: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
    H: Stands,
> FrameSource for Port<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    const BRINGER: Bringer = match H::PARTIAL {
        // Below the data's level, which cuts in.
        Partial::Waits => Bringer::TakesTheHart,
        Partial::Goes => Bringer::WorksBeside,
    };

    type Held = Kept<L, PEERS>;
    type CopyPlace = C;

    #[optimize(speed)] fn take_places(&mut self, mut next: impl FnMut() -> Option<C>) {
        // A radio that lacks no place takes them at its next round. One that lacks one is told once, by the
        // end of these: on a level above this task it would else come between two of them, for a frame each.
        let mut places = self.places.to_asker();
        while self.giving == Giving::Goes && self.out < COPIES {
            let Some(cell) = places.try_reserve() else {
                return;
            };
            let Some(place) = next() else { return };
            cell.send(place);
            self.out = self.out.saturating_add(1);
        }
    }

    /// The buffers that came are given back too, so a composition whose network has stopped while its
    /// radio runs goes on asking this: a buffer that nobody gives back holds the radio's
    /// retirement.
    fn poll_home(&mut self, cx: &mut Context<'_>, mut home: impl FnMut(C)) -> Poll<()> {
        self.close();
        loop {
            // Without a cell the rest stays: the next look gives it back.
            while let Some(cell) = self.answers.try_reserve()
                && let Some(came) = self.came.pop_front()
            {
                cell.send(came.grant.unused());
            }
            match core::mem::replace(&mut self.front, Front::Lane) {
                Front::Lane => {}
                // Its cell too: the next word of a unit is of the next one there.
                Front::Unit(_) => {
                    if let Some(unit) = self.units.next_held() {
                        unit.let_go();
                    }
                }
                Front::Copied(frame) => {
                    self.out = self.out.saturating_sub(1);
                    home(frame.place);
                }
            }
            while let Some(place) = self.returned() {
                home(place);
            }
            // Each registers, so both are asked.
            let returned = self.empty.poll_ready(cx).is_ready();
            let came = self.lane.poll_ready(cx).is_ready();
            if came {
                self.pull();
            }
            if !came && !returned {
                return if self.out == 0 {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                };
            }
        }
    }

    #[optimize(speed)] fn take_frame(
        &mut self,
        mut read: impl FnOnce(EthernetFrameView<'_>, Holding) -> Keep,
    ) -> Taken<Self::Held, C> {
        if let Some(place) = self.returned() {
            return Taken::Returned(place);
        }
        loop {
            self.pull();
            let next = match core::mem::replace(&mut self.front, Front::Lane) {
                Front::Lane => return Taken::Empty,
                Front::Copied(frame) => {
                    self.out = self.out.saturating_sub(1);
                    return Taken::Copied(frame);
                }
                Front::Unit(next) => next,
            };
            let Some(unit) = self.units.next_held() else {
                continue;
            };
            let went = unit.look(|data| {
                let Some((msdu, behind)) = data.msdu(next) else {
                    return Went::Nothing(read);
                };
                if data.msdu(behind).is_some() {
                    read(view(msdu), Holding::Copied(CopyReason::Format));
                    return Went::Before(behind);
                }
                // The last of several has the unit to itself, and is not the first, which
                // whoever keeps the unit reads.
                if next != NextMsdu::FIRST {
                    read(view(msdu), Holding::Copied(CopyReason::Format));
                    return Went::Last(Keep::Drop);
                }
                Went::Last(read(view(msdu), Holding::Lendable))
            });
            match went {
                Went::Nothing(back) => {
                    unit.let_go();
                    read = back;
                }
                Went::Before(behind) => {
                    self.front = Front::Unit(behind);
                    return Taken::Read;
                }
                Went::Last(Keep::Drop) => {
                    unit.let_go();
                    return Taken::Read;
                }
                Went::Last(Keep::Keep) => return Taken::Kept(Kept(unit.take())),
            }
        }
    }

    #[optimize(speed)] fn link(&self) -> LinkSnapshot {
        let changes = self.changes;
        match self.bearer() {
            None => LinkSnapshot {
                changes,
                ..LinkSnapshot::DOWN
            },
            Some(link) => LinkSnapshot {
                state: LinkState::Up,
                epoch: u64::from(link.number),
                changes,
            },
        }
    }
}

#[optimize(speed)] const fn view(msdu: MsduParts<'_>) -> EthernetFrameView<'_> {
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
