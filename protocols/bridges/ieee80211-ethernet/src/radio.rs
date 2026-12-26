//! The radio's end: the network, as the engine sees it.

use core::cell::Cell;
use core::mem::MaybeUninit;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{QueueNotify, WakingSpscReceiver, WakingSpscSender};
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_datapath::engine::{CopyPermit, LendPermit, Peer, Room};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, Receives, Sends};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::lanes::{Down, Marked, PRIORITIES, Peers, Station, Unheard, at};

/// The writing ends of the two lanes that go down: the words in their order, and the units.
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
    WakingSpscSender<'p, Down<B, PEERS, MSDU>, LANE, M, Unheard>,
    WakingSpscSender<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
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

/// Whether the engine asked for room and was given none, with nothing given since.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Nothing,
    InVain,
}

/// The radio's end of an interface's [`Lanes`](crate::Lanes): it stays with the task that has the
/// engine. Nothing here waits, and nothing refuses.
///
/// `GROUP` is [`Sends::GROUP_FRAMES`].
pub struct Radio<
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
    const GROUP: u8,
> {
    lane: WakingSpscSender<'p, Down<B, PEERS, MSDU>, LANE, M, Unheard>,
    answers: WakingSpscReceiver<'p, Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    units: WakingSpscSender<'p, LentData<L, PEERS>, UNITS, Unheard, N>,
    marks: Marked,
    marked: &'p N,
    /// What waits by priority, taken from the marks and not yet by the engine: never dropped, but
    /// held while a change of the peer's link is not read.
    waits: [Peers; PRIORITIES],
    links: [Told; PEERS],
    asked: Cell<Asked>,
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
    N: QueueNotify,
    M: QueueNotify,
    const GROUP: u8,
> Radio<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP>
{
    /// The end, made in `place`, where it stays.
    pub(crate) fn place(
        place: &'p mut MaybeUninit<Self>,
        (lane, units): Downward<'p, B, L, PEERS, MSDU, UNITS, LANE, N, M>,
        answers: WakingSpscReceiver<'p, Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
        (marks, marked): (Marked, &'p N),
    ) -> &'p mut Self {
        place.write(Self {
            lane,
            answers,
            units,
            marks,
            marked,
            waits: [Peers::NONE; PRIORITIES],
            links: [Told::All; PEERS],
            asked: Cell::new(Asked::Nothing),
        })
    }

    /// Ready if the network raised something or answered; if not, `cx` hears of it. It stands until
    /// the engine's next intake.
    pub fn poll_sends(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let answered = self.answers.poll_ready(cx);
        self.marked.register(cx);
        self.look();
        let goes = |waits: &Peers| waits.each().any(|peer| self.is_read(peer));
        if self.waits.iter().any(goes) {
            Poll::Ready(())
        } else {
            answered
        }
    }

    /// Ready if there is room for a received unit again, since the engine asked in vain; if not,
    /// `cx` hears of it. It stands until the engine's next receive round.
    pub fn poll_receives(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.asked.get() == Asked::Nothing {
            return Poll::Pending;
        }
        self.units.poll_room(cx)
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
    }

    /// Put the change in the lane, where `peer` has none.
    fn tell(&mut self, peer: Peer<PEERS>, station: Option<Station>) {
        *peer.index().slot(&mut self.links) = Told::InLane;
        self.send(Down::Link { peer, to: station });
    }

    /// The lane has a cell for whatever is sent: see [`crate::lanes`].
    fn send(&self, down: Down<B, PEERS, MSDU>) {
        let _sent = self.lane.try_send(down);
    }
}

impl<
    B,
    L,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
    const GROUP: u8,
> Receives<L, PEERS> for Radio<'_, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP>
{
    fn round_begins(&mut self) {
        self.asked.set(Asked::Nothing);
    }

    fn room(&self, _: Peer<PEERS>) -> Room {
        let units = self.units.free_capacity();
        // A unit has one cell whatever is in it: who is told of one waits for no more.
        if units == 0 {
            self.asked.set(Asked::InVain);
        }
        Room::new(u8::try_from(units).unwrap_or(u8::MAX), 0)
    }

    fn lent(&mut self, _: LendPermit, data: LentData<L, PEERS>) {
        self.asked.set(Asked::Nothing);
        // Given for a cell: without one it would go home here.
        if self.units.try_send_held(data).is_ok() {
            self.send(Down::Unit);
        }
    }

    /// Never called: [`Self::room`] has none for a copy.
    fn copied(&mut self, _: Peer<PEERS>, _: CopyPermit, _: MsduParts<'_>) {}
}

impl<
    B,
    L,
    const PEERS: usize,
    const MSDU: usize,
    const BUFFERS: usize,
    const UNITS: usize,
    const LANE: usize,
    N: QueueNotify,
    M: QueueNotify,
    const GROUP: u8,
> Sends<B, PEERS, MSDU> for Radio<'_, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP>
{
    const BUFFERS: usize = BUFFERS;
    const GROUP_FRAMES: u8 = GROUP;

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
        self.send(Down::Grant(grant));
    }

    fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>> {
        self.answers.try_receive()
    }
}
