//! What lies between the two ends.
//!
//! **One lane goes down**, in one order: the changes of the links, the buffers that the engine
//! lends and the units that it received. So a buffer is answered behind every unit that was given
//! before it, and a link is known before a buffer for it comes. The units lie in a lane of their own,
//! `UNITS` of them, and the first has a word for each. It has a cell for every word that can be in
//! it: `LANE` is the sum of the three.
//!
//! - *Buffers*: no more are out than the engine lends at once, and one that lends more than
//!   `BUFFERS` does not build with it.
//! - *Links*: a peer has one change in the lane. A newer one waits at the radio's end until the
//!   network's has read it, and only the newest of those does.
//! - *Units*: [`Radio`] gives the engine room for those alone that have a cell in their lane.
//!
//! **Up go** the answers, a lane with a cell a buffer, and [`Marks`]: what waits for a peer, and
//! whose change was read. A mark is a bit, so it finds room however often it is made.

use core::task::Context;

use oer_portable_memory_hand_over::{
    Latch, LatchRaise, LatchSet, LatchTake, QueueNotify, WakingSpscQueue,
};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant};

use crate::{Port, Radio};

/// What the interface of a network is: which way a frame goes there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interface {
    /// A station: everything goes to its access point.
    Station,
    /// An access point: a frame goes to the client it is for, and one to a group to the group.
    AccessPoint,
}

/// What goes from the radio to the network.
pub(crate) enum Down<B, const PEERS: usize, const MSDU: usize> {
    /// The link of a peer from here on: its station, or none.
    Link {
        peer: Peer<PEERS>,
        station: Option<Eui48>,
    },
    /// A buffer for a frame, over the link that the lane said last.
    Grant(Grant<B, PEERS, MSDU>),
    /// A buffer over a link that the lane has not said yet: nobody can write a frame for it.
    Early(Grant<B, PEERS, MSDU>),
    /// A received unit: the next of its lane.
    Unit,
}

/// The notify of an end that nobody waits at: what is said there is found behind another word, or
/// there is always a cell.
pub(crate) struct Unheard;

impl QueueNotify for Unheard {
    fn register(&self, _: &mut Context<'_>) {}
    fn notify(&self) {}
}

/// Bits of peers, or of user priorities.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Bits(u32);

impl Bits {
    pub(crate) const NONE: Self = Self(0);

    /// The bit of `number`, which is below 32: a peer's ([`Marks`] checks it) or a priority's.
    pub(crate) const fn one(number: u8) -> Self {
        Self(1_u32.wrapping_shl(number as u32))
    }

    pub(crate) const fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub(crate) const fn has(self, number: u8) -> bool {
        self.0 & Self::one(number).0 != 0
    }

    pub(crate) const fn is_none(self) -> bool {
        self.0 == 0
    }
}

impl LatchSet for Bits {
    fn word(self) -> u32 {
        self.0
    }

    fn of_word(word: u32) -> Self {
        Self(word)
    }
}

/// The marks that the network's end makes: which priorities wait for each peer, for which peers
/// some do, and whose change of link was read.
pub struct Marks<const PEERS: usize> {
    waits: [Latch<Bits>; PEERS],
    peers: Latch<Bits>,
    read: Latch<Bits>,
}

/// The radio's ends of them.
pub(crate) struct Marked<const PEERS: usize> {
    pub(crate) waits: [LatchTake<Bits>; PEERS],
    pub(crate) peers: LatchTake<Bits>,
    pub(crate) read: LatchTake<Bits>,
}

/// The network's.
pub(crate) struct Marking<const PEERS: usize> {
    pub(crate) waits: [LatchRaise<Bits>; PEERS],
    pub(crate) peers: LatchRaise<Bits>,
    pub(crate) read: LatchRaise<Bits>,
}

impl<const PEERS: usize> Marks<PEERS> {
    /// None is made.
    #[must_use]
    pub const fn new() -> Self {
        const {
            if PEERS > 32 {
                panic!("a peer is a bit of one word");
            }
        }
        Self {
            waits: [const { Latch::new() }; PEERS],
            peers: Latch::new(),
            read: Latch::new(),
        }
    }

    fn split(&'static mut self) -> (Marked<PEERS>, Marking<PEERS>) {
        let (raised, taken) = Latch::split_each(&mut self.waits);
        let (raise_peers, peers) = self.peers.split();
        let (raise_read, read) = self.read.split();
        (
            Marked {
                waits: taken,
                peers,
                read,
            },
            Marking {
                waits: raised,
                peers: raise_peers,
                read: raise_read,
            },
        )
    }
}

impl<const PEERS: usize> Default for Marks<PEERS> {
    fn default() -> Self {
        Self::new()
    }
}

/// The lanes of one interface, for an engine of `PEERS` peers and frames of `MSDU` octets behind
/// their Ethernet header, which lends `BUFFERS` buffers `B` at once and received units `L`.
///
/// `N` tells the radio's task and `M` the network's: which wake crosses there is the
/// composition's to know, and so is where this lies.
pub struct Lanes<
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
    down: WakingSpscQueue<Down<B, PEERS, MSDU>, LANE, M, Unheard>,
    answers: WakingSpscQueue<Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    units: WakingSpscQueue<LentData<L, PEERS>, UNITS, Unheard, N>,
    /// Tells the radio of the marks.
    marked: N,
}

/// The radio's end, and the network's.
type Ends<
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
> = (
    Radio<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP>,
    Port<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>,
);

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
> Lanes<B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>
{
    /// Empty lanes. `network` tells the network of what goes down; the others tell the radio of
    /// `answers`, of `room` for a unit, and that something was `marked`.
    #[must_use]
    pub const fn new(network: M, answers: N, room: N, marked: N) -> Self {
        const {
            if LANE != BUFFERS.saturating_add(PEERS).saturating_add(UNITS) {
                panic!("the lane has a cell a buffer, one a peer and one a unit");
            }
            if UNITS == 0 || UNITS > u8::MAX as usize {
                panic!("the engine reads the room for units as an octet, and brings none without");
            }
        }
        Self {
            down: WakingSpscQueue::with_notifies(network, Unheard),
            answers: WakingSpscQueue::with_notifies(answers, Unheard),
            units: WakingSpscQueue::with_notifies(Unheard, room),
            marked,
        }
    }

    /// The two ends, for `interface`, whose network keeps `GROUP` frames to a group at the most
    /// (none of a station's).
    pub fn split<'p, const GROUP: u8>(
        &'p mut self,
        marks: &'static mut Marks<PEERS>,
        interface: Interface,
    ) -> Ends<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP> {
        let (send, receive) = self.down.split();
        let (answer, answers) = self.answers.split();
        let (give, units) = self.units.split();
        let (marked, marking) = marks.split();
        let tells = &self.marked;
        (
            Radio::new((send, give), answers, (marked, tells)),
            Port::new((receive, units), answer, (marking, tells), interface),
        )
    }
}
