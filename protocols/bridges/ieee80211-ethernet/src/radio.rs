//! The radio's end: the network, as the engine sees it.

use core::cell::Cell;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::{Context, Poll};
use oer_portable_values_bounded::copy;
use oer_protocols_network_contracts_ethernet::{CopiedFrame, CopyPlace, Slot};

use oer_portable_memory_hand_over::{QueueNotify, WakingSpscReceiver, WakingSpscSender};
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_datapath::engine::{CopyPermit, LendPermit, Peer, Room};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{
    self, Answer, Grant, Receives, Sends, Stands,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::both::RadioEnd;
use crate::lanes::{Down, Marked, PRIORITIES, Peers, Said, Station, Unheard, at};

/// The writing ends of what goes to the network: the words in their order, the units, the frames
/// that were copied, and the places that come home empty.
type ToNetwork<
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
    WakingSpscSender<'p, Down<B, PEERS, MSDU>, LANE, M, Unheard>,
    WakingSpscSender<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
    WakingSpscSender<'p, CopiedFrame<C>, COPIES, Unheard, Unheard>,
    WakingSpscSender<'p, C, COPIES, M, Unheard>,
);

/// The reading ends of what comes from it: the answers, and places to copy into.
type FromNetwork<
    'p,
    B,
    C,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const COPIES: usize,
    N,
> = (
    WakingSpscReceiver<'p, Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    WakingSpscReceiver<'p, C, COPIES, N, Unheard>,
);

/// What the network's end knows of a peer's link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    /// All: it read the last change.
    All,
    /// The last change is in the lane.
    InLane,
    /// A change is in the lane, and this one goes behind it.
    Behind(Option<Station>),
}

/// Which room the engine found none of as it asked, with nothing given since.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lacked {
    Nothing,
    /// A cell for a unit.
    Cell,
    /// A place to copy into.
    Place,
    Both,
}

/// Whether the network gives places to copy into.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Network {
    Gives,
    /// It said that it gives none any more: what comes back empty goes home at once.
    Closed,
}

/// Whether the radio still copies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Copying {
    Goes,
    /// It said that it does not.
    Ended,
}

/// What became of the frames that could not be lent, since [`Radio::counted`] was asked last.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counted {
    /// Copied into a place of the network's.
    pub copied: u32,
    /// Longer than such a place, and dropped: longer than the network's own packets may be.
    pub too_long: u32,
}

/// The radio's end of an interface's [`Lanes`](crate::Lanes): it stays with the task that has the
/// engine. Nothing here waits, and nothing refuses.
///
/// **A network below the radio's level is told once of all that a pass put down** ([`Stands::TOLD`]): where the task
/// asks what the network has ([`RadioEnd::poll_sends`]), which is the first thing it does behind a pass. A change of a
/// link is told of at once, with all that was put down before it: no pass may stand behind the last one, and each link
/// ends in it. A network on a hart of its own is told of each thing as it is put down.
pub struct Radio<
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
    lane: WakingSpscSender<'p, Down<B, PEERS, MSDU>, LANE, M, Unheard>,
    answers: WakingSpscReceiver<'p, Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    units: WakingSpscSender<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
    /// Where a frame is copied and what came of it: the places at hand, those on their way here, and
    /// the two ways back.
    held: heapless::Vec<C, COPIES>,
    places: WakingSpscReceiver<'p, C, COPIES, N, Unheard>,
    written: WakingSpscSender<'p, CopiedFrame<C>, COPIES, Unheard, Unheard>,
    empty: WakingSpscSender<'p, C, COPIES, M, Unheard>,
    network: Network,
    copying: Copying,
    counted: Counted,
    marks: Marked,
    marked: &'p N,
    /// What waits by priority, taken from the marks and not yet by the engine: never dropped, but
    /// held while a change of the peer's link is not read.
    waits: [Peers; PRIORITIES],
    links: [Told; PEERS],
    lacked: Cell<Lacked>,
    stands: PhantomData<fn() -> H>,
}

impl<
    'p,
    B,
    L,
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
> Radio<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    /// The end, made in `place`, where it stays.
    pub(crate) fn place(
        place: &'p mut MaybeUninit<Self>,
        (lane, units, written, empty): ToNetwork<
            'p,
            B,
            L,
            C,
            PEERS,
            MSDU,
            UNITS,
            COPIES,
            LANE,
            N,
            M,
        >,
        (answers, places): FromNetwork<'p, B, C, PEERS, MSDU, BUFFERS, COPIES, N>,
        (marks, marked): (Marked, &'p N),
    ) -> &'p mut Self {
        place.write(Self {
            lane,
            answers,
            units,
            held: heapless::Vec::new(),
            places,
            written,
            empty,
            network: Network::Gives,
            copying: Copying::Goes,
            counted: Counted::default(),
            marks,
            marked,
            waits: [Peers::NONE; PRIORITIES],
            links: [Told::All; PEERS],
            lacked: Cell::new(Lacked::Nothing),
            stands: PhantomData,
        })
    }

    /// What became of the frames that could not be lent, since this was asked last. Those that found
    /// no place are the engine's to count: it copies them at once or refuses them.
    pub const fn counted(&mut self) -> Counted {
        core::mem::replace(
            &mut self.counted,
            Counted {
                copied: 0,
                too_long: 0,
            },
        )
    }

    /// The radio is taken down for good: bring home every place that it could still copy into.
    /// Ready once none is here and none can come; `cx` hears of it.
    ///
    /// The network answers it in its next turn, so it runs yet, or was recalled before.
    pub fn poll_end_copies(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.copying == Copying::Goes {
            self.copying = Copying::Ended;
            self.send(Down::Gone);
            #[cfg(target_arch = "riscv32")]
            oer_portable_machine_riscv::passes::told();
            self.lane.flush();
        }
        self.marked.register(cx);
        self.look();
        match self.network {
            Network::Gives => Poll::Pending,
            Network::Closed => Poll::Ready(()),
        }
    }

    /// Look at the marks.
    ///
    /// What waits is taken first ([`Marks`](crate::Marks)). A mark of the link before may be held
    /// with one of the new: a bit too many, for which the engine lends a buffer that comes back
    /// unused.
    fn look(&mut self) {
        for (waits, marks) in self.waits.iter_mut().zip(&mut self.marks.waits) {
            *waits = waits.and(marks.take());
        }
        // What it gave before it said so is in the lane.
        if self.marks.closed.take() == Said::It {
            self.network = Network::Closed;
            self.hold_places();
            while let Some(place) = self.held.pop() {
                self.send_home(place);
            }
        }
        for peer in self.marks.read.take().each() {
            match peer.index().read(&self.links) {
                Told::Behind(station) => self.tell(peer, station),
                Told::InLane | Told::All => *peer.index().slot(&mut self.links) = Told::All,
            }
        }
    }

    /// Whether the network has read the last change of `peer`'s link.
    fn is_read(&self, peer: Peer<PEERS>) -> bool {
        peer.index().read(&self.links) == Told::All
    }

    /// The link of `peer` changed.
    fn change(&mut self, peer: Peer<PEERS>, station: Option<Station>) {
        match peer.index().read(&self.links) {
            Told::All => self.tell(peer, station),
            Told::InLane | Told::Behind(_) => {
                *peer.index().slot(&mut self.links) = Told::Behind(station);
            }
        }
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::told();
        self.lane.flush();
    }

    /// Take the places that came. There are `COPIES` of them in all.
    fn hold_places(&mut self) {
        while let Some(place) = self.places.try_receive() {
            if let Err(place) = self.held.push(place) {
                self.send_home(place);
            }
        }
    }

    /// Give back a place that holds no frame: there is a cell for each.
    fn send_home(&self, place: C) {
        let _sent = self.empty.try_send(place);
    }

    /// Put the change in the lane, where `peer` has none.
    fn tell(&mut self, peer: Peer<PEERS>, station: Option<Station>) {
        *peer.index().slot(&mut self.links) = Told::InLane;
        self.send(Down::Link { peer, to: station });
    }

    /// The lane has a cell for whatever is sent: see [`crate::lanes`]. The network hears of it as [`Stands::TOLD`] has
    /// it.
    fn send(&self, down: Down<B, PEERS, MSDU>) {
        #[cfg(target_arch = "riscv32")]
        match H::TOLD {
            network::Told::BehindThePass => oer_portable_machine_riscv::passes::held(),
            network::Told::AtOnce => oer_portable_machine_riscv::passes::tick(10),
        }
        let _sent = match H::TOLD {
            network::Told::BehindThePass => self.lane.try_send_held(down),
            network::Told::AtOnce => self.lane.try_send(down),
        };
    }
}

impl<
    B,
    L,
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
> Receives<L, PEERS> for Radio<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    /// The places to copy into are taken here alone: a round copies no more frames than there are at
    /// its beginning, whatever the network gives meanwhile on another hart.
    fn round_begins(&mut self) {
        self.lacked.set(Lacked::Nothing);
        self.hold_places();
    }

    fn room(&self, _: Peer<PEERS>) -> Room {
        let (cells, places) = (self.units.free_capacity(), self.held.len());
        // A unit has one cell whatever is in it, and each MSDU that is copied a place.
        self.lacked.set(match (cells, places) {
            (0, 0) => Lacked::Both,
            (0, _) => Lacked::Cell,
            (_, 0) => Lacked::Place,
            (_, _) => Lacked::Nothing,
        });
        let octet = |count| u8::try_from(count).unwrap_or(u8::MAX);
        Room::new(octet(cells), octet(places))
    }

    fn lent(&mut self, _: LendPermit, data: LentData<L, PEERS>) {
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::gives(false);
        self.lacked.set(Lacked::Nothing);
        // Given for a cell: without one it would go home here.
        if self.units.try_send_held(data).is_ok() {
            self.send(Down::Unit);
        }
    }

    /// Longest run: a copy of a packet of the network's, `COPIES` times a round. Of 1 500 octets into
    /// the PSRAM it is some 15 us with nobody beside, and 47 us beside a DMA that writes there and
    /// the other hart. **That is calculated** from the cache's and the bus's figures
    /// (`HW_S31_L1_CACHE_COUNTERS_20261226`, `HW_S31_HARTS_BESIDE_THE_DMA_20261225`) and measured by
    /// nobody. It is to be held against the time between two frames at 40 MHz of HT, 80 us for so
    /// many octets at 150 Mbit/s.
    fn copied(&mut self, _: Peer<PEERS>, _: CopyPermit, msdu: MsduParts<'_>) {
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::gives(true);
        self.lacked.set(Lacked::Nothing);
        let Some(place) = self.held.last_mut() else {
            return;
        };
        let mut room = Slot::new(place.octets());
        let Some(length) = room.filled(msdu.payload.len()) else {
            self.counted.too_long = self.counted.too_long.saturating_add(1);
            return;
        };
        copy(room.octets(), msdu.payload);
        let Some(place) = self.held.pop() else {
            return;
        };
        self.counted.copied = self.counted.copied.saturating_add(1);
        let frame = CopiedFrame {
            destination: msdu.destination,
            source: msdu.source,
            ether_type: msdu.ether_type,
            length,
            place,
        };
        if self.written.try_send_held(frame).is_ok() {
            self.send(Down::Copy);
        }
    }
}

impl<
    B,
    L,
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
> Sends<B, PEERS, MSDU> for Radio<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    const BUFFERS: usize = BUFFERS;
    type Stands = H;

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48, sleeps: Duration) {
        self.change(
            peer,
            Some(Station {
                address: station,
                sleeps,
            }),
        );
    }

    fn left(&mut self, peer: Peer<PEERS>) {
        self.change(peer, None);
    }

    fn raised(&mut self) -> QueueSet<PEERS> {
        self.look();
        let mut raised = QueueSet::EMPTY;
        for priority in WmmUserPriority::ALL {
            let waits = at(priority).read(&self.waits);
            let mut goes = Peers::NONE;
            for peer in waits.each().filter(|peer| self.is_read(*peer)) {
                raised.insert(QueueId::new(peer, priority));
                goes = goes.and(Peers::one(peer));
            }
            *at(priority).slot(&mut self.waits) = waits.without(goes);
        }
        raised
    }

    /// **The buffer is for the link that the lane said last of its peer, or for none that a frame is
    /// written over.** While a newer change waits here, another is unread in the lane, before the
    /// buffer:
    ///
    /// - *It is the end of a link.* The network reads it first, knows no link of the peer, and
    ///   gives the buffer back.
    /// - *It is the beginning of a link A*, and the peer has another since. The network would write
    ///   a frame for A in it, but no such buffer comes, for its bit has two sources. What was
    ///   raised is held here until the change is read. An answer that more waits was written over
    ///   a link that the network had read. If that was the link before A, the answer was there
    ///   before its end was marked read, so the intake behind A's beginning took it, and A's end
    ///   cleared its bit. If it was A, it was written behind the mark that A was read, which the
    ///   intake sees, since it takes the marks behind the answers.
    ///
    /// The two promises that this stands on are the engine's ([`Sends`]).
    fn grant(&mut self, grant: Grant<B, PEERS, MSDU>) {
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::count(0);
        self.send(Down::Grant(grant));
    }

    fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>> {
        let answer = self.answers.try_receive();
        #[cfg(target_arch = "riscv32")]
        if answer.is_some() {
            oer_portable_machine_riscv::passes::takes();
        }
        answer
    }
}

impl<
    B,
    L,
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
> RadioEnd<B, L, PEERS, MSDU>
    for Radio<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    fn poll_sends(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let answered = self.answers.poll_ready(cx);
        self.marked.register(cx);
        self.look();
        // Behind the look, which may have sent a change of a link.
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::told();
        self.lane.flush();
        let goes = |waits: &Peers| waits.each().any(|peer| self.is_read(peer));
        #[cfg(target_arch = "riscv32")]
        oer_portable_machine_riscv::passes::cause(
            u32::from(answered.is_ready()) << 2 | u32::from(self.waits.iter().any(goes)) << 3,
        );
        if self.waits.iter().any(goes) {
            Poll::Ready(())
        } else {
            answered
        }
    }

    fn poll_receives(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let (cell, place) = match self.lacked.get() {
            Lacked::Nothing => return Poll::Pending,
            Lacked::Cell => (true, false),
            Lacked::Place => (false, true),
            Lacked::Both => (true, true),
        };
        let room = cell && self.units.poll_room(cx).is_ready();
        let copies = place && self.places.poll_asked(cx).is_ready();
        if room || copies {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
