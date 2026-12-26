//! The radio's end: the network, as the engine sees it.

use core::cell::Cell;
use core::task::{Context, Poll};

use oer_portable_memory_hand_over::{QueueNotify, WakingSpscReceiver, WakingSpscSender};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::FrameRoom;
use oer_protocols_ieee80211_core_datapath::engine::{CopyPermit, LendPermit, Peer, Room};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, Receives, Sends};
use oer_protocols_ieee80211_core_datapath::queues::{QueueId, QueueSet};
use oer_protocols_ieee80211_wire::data::MsduParts;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::lanes::{Bits, Down, Marked, Unheard};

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
    Behind(Option<Eui48>),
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
    marks: Marked<PEERS>,
    marked: &'p N,
    /// What waits, taken from the marks and not yet by the engine.
    waits: [Bits; PEERS],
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
    pub(crate) fn new(
        (lane, units): Downward<'p, B, L, PEERS, MSDU, UNITS, LANE, N, M>,
        answers: WakingSpscReceiver<'p, Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
        (marks, marked): (Marked<PEERS>, &'p N),
    ) -> Self {
        Self {
            lane,
            answers,
            units,
            marks,
            marked,
            waits: [Bits::NONE; PEERS],
            links: [Told::All; PEERS],
            asked: Cell::new(Asked::Nothing),
        }
    }

    /// Ready if the network raised something or answered; if not, `cx` hears of it. It stands until
    /// the engine's next intake.
    pub fn poll_sends(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let answered = self.answers.poll_ready(cx);
        self.marked.register(cx);
        self.look();
        if self.waits.iter().all(|waits| waits.is_none()) {
            answered
        } else {
            Poll::Ready(())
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
    fn look(&mut self) {
        // In this order: whoever read a change marks what waits behind that, so what waits for the
        // new link is seen with the change read.
        let peers = self.marks.peers.take();
        let read = self.marks.read.take();
        if peers.is_none() && read.is_none() {
            return;
        }
        for peer in Peer::<PEERS>::every() {
            let index = peer.index();
            if read.has(peer.to_u8()) {
                match index.read(&self.links) {
                    Told::Behind(station) => self.tell(peer, station),
                    Told::InLane | Told::All => *index.slot(&mut self.links) = Told::All,
                }
            }
            if peers.has(peer.to_u8()) {
                let waits = index.slot(&mut self.marks.waits).take();
                // What was marked before the last change was read waits for the link before it.
                if index.read(&self.links) == Told::All {
                    let all = index.slot(&mut self.waits);
                    *all = all.and(waits);
                }
            }
        }
    }

    /// The link of `peer` changed.
    fn change(&mut self, peer: Peer<PEERS>, station: Option<Eui48>) {
        *peer.index().slot(&mut self.waits) = Bits::NONE;
        match peer.index().read(&self.links) {
            Told::All => self.tell(peer, station),
            Told::InLane | Told::Behind(_) => {
                *peer.index().slot(&mut self.links) = Told::Behind(station);
            }
        }
    }

    /// Put the change in the lane, where `peer` has none.
    fn tell(&mut self, peer: Peer<PEERS>, station: Option<Eui48>) {
        *peer.index().slot(&mut self.links) = Told::InLane;
        self.send(Down::Link { peer, station });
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
    B: FrameRoom,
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

    fn linked(&mut self, peer: Peer<PEERS>, station: Eui48) {
        self.change(peer, Some(station));
    }

    fn left(&mut self, peer: Peer<PEERS>) {
        self.change(peer, None);
    }

    fn raised(&mut self) -> QueueSet<PEERS> {
        self.look();
        let mut raised = QueueSet::EMPTY;
        for peer in Peer::every() {
            let waits = core::mem::take(peer.index().slot(&mut self.waits));
            for priority in WmmUserPriority::ALL {
                if waits.has(priority.value()) {
                    raised.insert(QueueId::new(peer, priority));
                }
            }
        }
        raised
    }

    fn grant(&mut self, grant: Grant<B, PEERS, MSDU>) {
        self.send(match grant.peer().index().read(&self.links) {
            Told::All | Told::InLane => Down::Grant(grant),
            Told::Behind(_) => Down::Early(grant),
        });
    }

    fn answer(&mut self) -> Option<Answer<B, PEERS, MSDU>> {
        self.answers.try_receive()
    }
}
