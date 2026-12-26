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

use core::mem::MaybeUninit;
use core::task::Context;

use oer_portable_memory_hand_over::{
    Latch, LatchRaise, LatchSet, LatchTake, QueueNotify, WakingSpscQueue,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;

use crate::{Port, Radio};

/// What the interface of a network is: which way a frame goes there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interface {
    /// A station: everything goes to its access point.
    Station,
    /// An access point: a frame goes to the client it is for, and one to a group to the group.
    AccessPoint,
}

/// Whom a link reaches, and how long it may sleep before it takes a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Station {
    pub(crate) address: Eui48,
    pub(crate) sleeps: Duration,
}

/// What goes from the radio to the network.
pub(crate) enum Down<B, const PEERS: usize, const MSDU: usize> {
    /// The link of a peer from here on, or none.
    Link {
        peer: Peer<PEERS>,
        to: Option<Station>,
    },
    /// A buffer for a frame.
    Grant(Grant<B, PEERS, MSDU>),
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

/// A set of peers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Peers(u32);

impl Peers {
    pub(crate) const NONE: Self = Self(0);

    /// `peer` alone, whose number is below 32 ([`Marks`] checks it).
    pub(crate) const fn one<const PEERS: usize>(peer: Peer<PEERS>) -> Self {
        Self(1_u32.wrapping_shl(peer.to_u8() as u32))
    }

    pub(crate) const fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub(crate) const fn has<const PEERS: usize>(self, peer: Peer<PEERS>) -> bool {
        self.0 & Self::one(peer).0 != 0
    }

    /// Each of them: a step a member, whatever the places for peers are.
    pub(crate) fn each<const PEERS: usize>(self) -> impl Iterator<Item = Peer<PEERS>> {
        let mut left = self.0;
        core::iter::from_fn(move || {
            let lowest = u8::try_from(left.trailing_zeros()).ok()?;
            left &= left.wrapping_sub(1);
            Peer::new(lowest)
        })
    }
}

impl LatchSet for Peers {
    fn word(self) -> u32 {
        self.0
    }

    fn of_word(word: u32) -> Self {
        Self(word)
    }
}

/// How many user priorities there are.
pub(crate) const PRIORITIES: usize = WmmUserPriority::ALL.len();

/// The place of `priority` in a table by priorities.
pub(crate) const fn at(priority: WmmUserPriority) -> Index<PRIORITIES> {
    Index::of_number(U32::<3>::field::<0>(priority.value() as u32))
}

/// The marks that the network's end makes: for which peers something of each priority waits, and
/// whose change of link was read.
///
/// **Their order.** The network marks what waits for a link behind the mark that it read the
/// link, and the radio takes them the other way round. So with a mark of a new link it has the
/// news that this link was read.
pub struct Marks {
    waits: [Latch<Peers>; PRIORITIES],
    read: Latch<Peers>,
}

/// The radio's ends of them.
pub(crate) struct Marked {
    pub(crate) waits: [LatchTake<Peers>; PRIORITIES],
    pub(crate) read: LatchTake<Peers>,
}

/// The network's.
pub(crate) struct Marking {
    pub(crate) waits: [LatchRaise<Peers>; PRIORITIES],
    pub(crate) read: LatchRaise<Peers>,
}

impl Marks {
    /// None is made.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            waits: [const { Latch::new() }; PRIORITIES],
            read: Latch::new(),
        }
    }

    fn split(&'static mut self) -> (Marked, Marking) {
        let (raise_waits, waits) = Latch::split_each(&mut self.waits);
        let (raise_read, read) = self.read.split();
        (
            Marked { waits, read },
            Marking {
                waits: raise_waits,
                read: raise_read,
            },
        )
    }
}

impl Default for Marks {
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

/// The places of the two ends, the radio's and the network's, for as long as the lanes are lent.
pub type Places<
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
    &'p mut MaybeUninit<Radio<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP>>,
    &'p mut MaybeUninit<Port<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>>,
);

/// The two ends, each in its place.
pub type Ends<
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
    &'p mut Radio<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP>,
    &'p mut Port<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M>,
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
            if PEERS > 32 {
                panic!("a peer is a bit of one word");
            }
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
    /// (none of a station's). Each is made in its place, where it stays: what crosses to its task
    /// is the reference.
    pub fn split<'p, const GROUP: u8>(
        &'p mut self,
        marks: &'static mut Marks,
        (radio, port): Places<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP>,
        interface: Interface,
    ) -> Ends<'p, B, L, PEERS, MSDU, BUFFERS, UNITS, LANE, N, M, GROUP> {
        let (send, receive) = self.down.split();
        let (answer, answers) = self.answers.split();
        let (give, units) = self.units.split();
        let (marked, marking) = marks.split();
        let tells = &self.marked;
        (
            Radio::place(radio, (send, give), answers, (marked, tells)),
            Port::place(port, (receive, units), answer, (marking, tells), interface),
        )
    }
}
