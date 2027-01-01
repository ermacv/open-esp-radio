//! The radio's end: the network, as the engine sees it.

use core::cell::Cell;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::task::{Context, Poll};
use oer_portable_values_bounded::copy;
use oer_protocols_network_contracts_ethernet::{CopiedFrame, CopyPlace, Slot};

use oer_portable_memory_hand_over::{
    QueueNotify, WakingSpscReceiver, WakingSpscSendPermit, WakingSpscSender,
};
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{
    Answer, BothLacked, CopiesFrames, First, Gives, GivesPlaces, Grant, GrantWay, LendsUnit,
    Receives, Room, Sends, Stands, TakesGrant,
};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::both::RadioEnd;
use crate::lanes::{Down, Marked, PRIORITIES, Peers, Said, Station, Unheard, at};

/// The writing ends of what goes to the network: the words in their order, the units, and the places that come
/// home empty.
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
    WakingSpscSender<'p, Down<B, C, PEERS, MSDU>, LANE, M, Unheard>,
    WakingSpscSender<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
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
pub(crate) enum Told {
    /// All: it read the last change.
    All,
    /// The last change is in the lane.
    InLane,
    /// A change is in the lane, and this one goes behind it.
    Behind(Option<Station>),
    /// None is in the lane, which had no cell for this one: it goes in the next pass.
    Here(Option<Station>),
}

/// Of which room the engine got less than it asked for, with nothing given whole since.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lacked {
    Nothing,
    /// A place to copy into.
    Place,
    Both,
}

/// What waits at the network.
enum Waits {
    /// Nothing, for any peer: what a pass over a silent network finds, and looks no further.
    Nothing,
    /// For these, by priority.
    For([Peers; PRIORITIES]),
}

impl Waits {
    /// Something waits for `peers` too, of `priority`.
    #[optimize(speed)] fn mark(&mut self, priority: WmmUserPriority, peers: Peers) {
        match self {
            Self::Nothing => {
                let mut all = [Peers::NONE; PRIORITIES];
                *at(priority).slot(&mut all) = peers;
                *self = Self::For(all);
            }
            Self::For(all) => {
                let waits = at(priority).slot(all);
                *waits = waits.and(peers);
            }
        }
    }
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

/// The cells of one received unit: its own, and that of the word that says so. Two machine words.
pub struct UnitCell<
    'n,
    B,
    L,
    C,
    const PEERS: usize,
    const MSDU: usize,
    const UNITS: usize,
    const LANE: usize,
    N,
    M,
> {
    unit: WakingSpscSendPermit<'n, LentData<L, PEERS>, UNITS, Unheard, N>,
    word: WakingSpscSendPermit<'n, Down<B, C, PEERS, MSDU>, LANE, M, Unheard>,
}

impl<
    B,
    L,
    C,
    const PEERS: usize,
    const MSDU: usize,
    const UNITS: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
> LendsUnit<L, PEERS> for UnitCell<'_, B, L, C, PEERS, MSDU, UNITS, LANE, N, M>
{
    /// The unit first: whoever reads the word finds it.
    #[optimize(speed)] fn lend(self, data: LentData<L, PEERS>) {
        self.unit.send(data);
        self.word.send(Down::Unit);
    }
}

/// The cell of one buffer.
pub struct GrantCell<'n, B, C, const PEERS: usize, const MSDU: usize, const LANE: usize, M>(
    WakingSpscSendPermit<'n, Down<B, C, PEERS, MSDU>, LANE, M, Unheard>,
);

impl<B, C, const PEERS: usize, const MSDU: usize, const LANE: usize, M: QueueNotify>
    TakesGrant<B, PEERS, MSDU> for GrantCell<'_, B, C, PEERS, MSDU, LANE, M>
{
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
    #[optimize(speed)] fn grant(self, grant: Grant<B, PEERS, MSDU>) {
        self.0.send(Down::Grant(grant));
    }
}

/// Places for so many frames, which the radio's end `end` holds, each with a cell of the lane. Two machine words.
pub struct HeldPlaces<'n, R> {
    end: &'n mut R,
    count: NonZeroU16,
}

/// The radio's end of an interface's [`Lanes`](crate::Lanes): it stays with the task that has the
/// engine. Nothing here waits. What finds no cell in a lane stays here for the next pass; the lanes are as long as what
/// can be in them, so nothing does.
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
    lane: WakingSpscSender<'p, Down<B, C, PEERS, MSDU>, LANE, M, Unheard>,
    answers: WakingSpscReceiver<'p, Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    units: WakingSpscSender<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
    /// Where a frame is copied: the places at hand, those on their way here, and the way of an empty one back.
    held: heapless::Vec<C, COPIES>,
    places: WakingSpscReceiver<'p, C, COPIES, N, Unheard>,
    empty: WakingSpscSender<'p, C, COPIES, M, Unheard>,
    network: Network,
    copying: Copying,
    counted: Counted,
    marks: Marked<'p>,
    marked: &'p N,
    /// What waits by priority, taken from the marks and not yet by the engine: never dropped, but
    /// held while a change of the peer's link is not read.
    waits: Waits,
    links: &'p mut [Told; PEERS],
    /// Of them those that are [`Told::Here`], so that a pass looks at no peer's link for it: there is seldom one.
    untold: Peers,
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
        (lane, units, empty): ToNetwork<'p, B, L, C, PEERS, MSDU, UNITS, COPIES, LANE, N, M>,
        (answers, places): FromNetwork<'p, B, C, PEERS, MSDU, BUFFERS, COPIES, N>,
        (marks, marked, links): (Marked<'p>, &'p N, &'p mut [Told; PEERS]),
    ) -> &'p mut Self {
        place.write(Self {
            lane,
            answers,
            units,
            held: heapless::Vec::new(),
            places,
            empty,
            network: Network::Gives,
            copying: Copying::Goes,
            counted: Counted::default(),
            marks,
            marked,
            waits: Waits::Nothing,
            links,
            untold: Peers::NONE,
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
        if self.copying == Copying::Goes
            && let Some(cell) = self.lane.try_reserve()
        {
            self.copying = Copying::Ended;
            cell.send(Down::Gone);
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
    #[optimize(speed)] fn look(&mut self) {
        if self.marks.any.take() == Said::It {
            self.take_marks();
        }
        if self.network == Network::Closed {
            while let Some(cell) = self.empty.try_reserve()
                && let Some(place) = self.held.pop()
            {
                cell.send(place);
            }
        }
    }

    #[optimize(speed)] fn take_marks(&mut self) {
        for (priority, marks) in WmmUserPriority::ALL.into_iter().zip(&mut self.marks.waits) {
            let marked = marks.take();
            if !marked.is_none() {
                self.waits.mark(priority, marked);
            }
        }
        // What it gave before it said so is in the lane.
        if self.marks.closed.take() == Said::It {
            self.network = Network::Closed;
            self.hold_places();
        }
        for peer in self.marks.read.take().each() {
            match peer.index().read(self.links) {
                Told::Behind(station) => self.tell(peer, station),
                Told::InLane | Told::All => *peer.index().slot(self.links) = Told::All,
                Told::Here(_) => {}
            }
        }
    }

    /// Whether the network has read the last change of `peer`'s link.
    #[optimize(speed)] fn is_read(&self, peer: Peer<PEERS>) -> bool {
        peer.index().read(self.links) == Told::All
    }

    /// The link of `peer` changed.
    fn change(&mut self, peer: Peer<PEERS>, station: Option<Station>) {
        match peer.index().read(self.links) {
            Told::All => self.tell(peer, station),
            Told::InLane | Told::Behind(_) => {
                *peer.index().slot(self.links) = Told::Behind(station);
            }
            Told::Here(_) => self.tell(peer, station),
        }
    }

    /// Take the places that came. There are `COPIES` of them in all, so there is room for each.
    #[optimize(speed)] fn hold_places(&mut self) {
        while !self.held.is_full()
            && let Some(place) = self.places.try_receive()
        {
            if self.held.push(place).is_err() {
                return;
            }
        }
    }

    /// For how many of `most` frames there are a place and a cell of the lane.
    #[optimize(speed)] fn copies(&self, most: NonZeroU16) -> Option<NonZeroU16> {
        let count = self.held.len().min(self.lane.free_capacity());
        let count = u16::try_from(count).unwrap_or(u16::MAX);
        NonZeroU16::new(count).map(|count| count.min(most))
    }

    /// Those, `count` of `most`: the rest is waited for.
    fn copying(&mut self, count: NonZeroU16, most: NonZeroU16) -> HeldPlaces<'_, Self> {
        self.lacked.set(if count == most {
            Lacked::Nothing
        } else {
            Lacked::Place
        });
        HeldPlaces { end: self, count }
    }

    /// Put the change in the lane, where `peer` has none; it stays here where the lane has no cell.
    fn tell(&mut self, peer: Peer<PEERS>, station: Option<Station>) {
        *peer.index().slot(self.links) = match self.lane.try_reserve() {
            Some(cell) => {
                cell.send(Down::Link { peer, to: station });
                self.untold = self.untold.without(Peers::one(peer));
                Told::InLane
            }
            None => {
                self.untold = self.untold.and(Peers::one(peer));
                Told::Here(station)
            }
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
    #[optimize(speed)] fn round_begins(&mut self) {
        self.lacked.set(Lacked::Nothing);
        self.hold_places();
    }

    type Cell<'n>
        = UnitCell<'n, B, L, C, PEERS, MSDU, UNITS, LANE, N, M>
    where
        Self: 'n;
    type Places<'n>
        = HeldPlaces<'n, Self>
    where
        Self: 'n;

    fn room(&self, _: Peer<PEERS>) -> Room {
        if self.units.free_capacity() == 0 && self.held.is_empty() {
            self.lacked.set(Lacked::Both);
            Room::NoneYet
        } else {
            Room::Some
        }
    }

    #[optimize(speed)] fn give(
        &mut self,
        _: Peer<PEERS>,
        first: First,
        most: NonZeroU16,
    ) -> Gives<Self::Cell<'_>, Self::Places<'_>> {
        let cell = self.units.free_capacity() != 0 && self.lane.free_capacity() != 0;
        match (first, cell, self.copies(most)) {
            (First::Places, _, Some(count)) | (First::Cell, false, Some(count)) => {
                Gives::Places(self.copying(count, most))
            }
            (First::Cell, true, _) | (First::Places, true, None) => {
                self.lacked.set(Lacked::Nothing);
                // Both cells before either is written.
                match (self.units.try_reserve(), self.lane.try_reserve()) {
                    (Some(unit), Some(word)) => Gives::Cell(UnitCell { unit, word }),
                    // They were free above, and nobody else fills them.
                    (None, _) | (_, None) => Gives::NoneYet,
                }
            }
            (_, false, None) => {
                self.lacked.set(Lacked::Both);
                Gives::NoneYet
            }
        }
    }

    fn places(&mut self, _: Peer<PEERS>, most: NonZeroU16) -> GivesPlaces<Self::Places<'_>> {
        match self.copies(most) {
            Some(count) => GivesPlaces::Places(self.copying(count, most)),
            None => {
                self.lacked.set(Lacked::Place);
                GivesPlaces::NoneYet
            }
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
    H,
> CopiesFrames
    for HeldPlaces<'_, Radio<'_, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>>
{
    fn count(&self) -> u16 {
        self.count.get()
    }

    /// Longest run: a copy of a packet of the network's, `COPIES` times a round. Of 1 500 octets into
    /// the PSRAM it is some 15 us with nobody beside, and 47 us beside a DMA that writes there and
    /// the other hart. **That is calculated** from the cache's and the bus's figures
    /// (`HW_S31_L1_CACHE_COUNTERS_20261226`, `HW_S31_HARTS_BESIDE_THE_DMA_20261225`) and measured by
    /// nobody. It is to be held against the time between two frames at 40 MHz of HT, 80 us for so
    /// many octets at 150 Mbit/s.
    fn copy(&mut self, msdu: MsduParts<'_>) {
        let end = &mut *self.end;
        let Some(place) = end.held.last_mut() else {
            // `Radio::copies` counted the places and the cells, and nobody else takes either.
            return;
        };
        let mut room = Slot::new(place.octets());
        let Some(length) = room.filled(msdu.payload.len()) else {
            end.counted.too_long = end.counted.too_long.saturating_add(1);
            return;
        };
        copy(room.octets(), msdu.payload);
        // The cell first: without one the place stays, and the frame is as one that no place was for.
        let Some(cell) = end.lane.try_reserve() else {
            return;
        };
        let Some(place) = end.held.pop() else {
            return;
        };
        end.counted.copied = end.counted.copied.saturating_add(1);
        cell.send(Down::Copy(CopiedFrame {
            destination: msdu.destination,
            source: msdu.source,
            ether_type: msdu.ether_type,
            length,
            place,
        }));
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
    type Way<'n>
        = GrantCell<'n, B, C, PEERS, MSDU, LANE, M>
    where
        Self: 'n;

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

    #[optimize(speed)] fn raised(&mut self, into: &mut QueueSet<PEERS>) {
        self.look();
        for peer in self.untold.each() {
            if let Told::Here(station) = peer.index().read(self.links) {
                self.tell(peer, station);
            }
        }
        let Waits::For(mut all) = core::mem::replace(&mut self.waits, Waits::Nothing) else {
            return;
        };
        let mut left = Peers::NONE;
        for priority in WmmUserPriority::ALL {
            let waits = at(priority).slot(&mut all);
            // Of eight priorities seldom more than one has something.
            if waits.is_none() {
                continue;
            }
            let mut goes = Peers::NONE;
            for peer in waits.each().filter(|peer| self.is_read(*peer)) {
                into.insert(QueueId::new(peer, priority));
                goes = goes.and(Peers::one(peer));
            }
            *waits = waits.without(goes);
            left = left.and(*waits);
        }
        if !left.is_none() {
            self.waits = Waits::For(all);
        }
    }

    #[optimize(speed)] fn way(&mut self, _: Peer<PEERS>) -> GrantWay<Self::Way<'_>> {
        match self.lane.try_reserve() {
            Some(cell) => GrantWay::Free(GrantCell(cell)),
            None => GrantWay::Taken,
        }
    }

    #[optimize(speed)] fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>> {
        let answer = self.answers.next_held()?.take();
        self.answers.tell_room();
        Some(answer)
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
    #[optimize(speed)] fn poll_sends(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let answered = self.answers.poll_ready(cx);
        self.marked.register(cx);
        self.look();
        let goes = |waits: &Peers| waits.each().any(|peer| self.is_read(peer));
        if let Waits::For(all) = &self.waits
            && all.iter().any(goes)
        {
            Poll::Ready(())
        } else {
            answered
        }
    }

    #[optimize(speed)] fn poll_receives(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let (cell, place) = match self.lacked.get() {
            Lacked::Nothing => return Poll::Pending,
            Lacked::Place => (false, true),
            Lacked::Both => (true, matches!(H::BOTH_LACKED, BothLacked::Either)),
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
