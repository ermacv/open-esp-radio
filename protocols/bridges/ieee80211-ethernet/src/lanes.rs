//! What lies between the two ends.
//!
//! **One lane goes down**, in one order: the changes of the links, the buffers that the engine
//! lends and the units that it received. So a buffer is answered behind every unit that was given
//! before it, and a link is known before a buffer for it comes. The units lie in a lane of their own,
//! `UNITS` of them, and the first has a word for each. It has a cell for every word that can be in
//! it: `LANE` is the sum of the three, of the copies, and of one for the word that the
//! radio copies no more.
//!
//! **A cell first**: whoever sends has the cell before the value leaves its owner, so a lane that were full would lose
//! nothing. The value stays where it was, and goes in the next pass.
//!
//! - *Buffers*: no more are out than the engine lends at once, and one that lends more than
//!   `BUFFERS` does not build with it.
//! - *Links*: a peer has one change in the lane. A newer one waits at the radio's end until the
//!   network's has read it, and only the newest of those does.
//! - *Copies*: the network gives `COPIES` places to copy into at the most, and each comes back
//!   before it is given again.
//! - *Units*: [`Radio`] gives the engine room for those alone that have a cell in their lane.
//!
//! **Up go** the answers, a lane with a cell a buffer, and [`Marks`]: what waits for a peer, and
//! whose change was read. A mark is a bit, so it finds room however often it is made.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::Context;

use oer_portable_memory_hand_over::{
    Latch, LatchRaise, LatchSet, LatchTake, QueueNotify, WakingSpscQueue,
};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;
use oer_portable_values_bounded::bits::U32;
use oer_protocols_ieee802_wire::{Eui48, ethernet::LONGEST_PAYLOAD};
use oer_protocols_ieee80211_core_datapath::engine::Peer;
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{Answer, Grant, Stands};
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_network_contracts_ethernet::{CopiedFrame, CopyPlace};

use crate::port::Link;
use crate::radio::Told;
use crate::{Port, Radio};

/// What the interface of a network is: which way a frame goes there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interface {
    /// A station: everything goes to its access point.
    Station,
    /// An access point: a frame goes to the client it is for, and one to a group to the group.
    ///
    /// DEPARTURE: IEEE Std 802.11-2024, 4.5.2.1, by which a frame of one station for another of the same BSS, or for a group,
    /// goes out through the access point it came by. Every received frame goes to the network of this interface alone,
    /// which answers for itself: two clients reach each other neither by a frame to one station nor by one to a group.
    /// An access point here serves its own network; by the owner's word, 2026-11-13.
    AccessPoint,
}

/// Whom a link reaches, and how long it may sleep before it takes a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Station {
    pub(crate) address: Eui48,
    pub(crate) sleeps: Duration,
}

/// What goes from the radio to the network.
pub(crate) enum Down<B, C, const PEERS: usize, const MSDU: usize> {
    /// The link of a peer from here on, or none.
    Link {
        peer: Peer<PEERS>,
        to: Option<Station>,
    },
    /// A buffer for a frame.
    Grant(Grant<B, PEERS, MSDU>),
    /// A received unit: the next of its lane.
    Unit,
    /// A frame that was copied, in its place of the network's.
    Copy(CopiedFrame<C>),
    /// The radio copies no more. Said once.
    Gone,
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

    pub(crate) const fn is_none(self) -> bool {
        self.0 == 0
    }

    #[optimize(speed)] pub(crate) const fn and(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[optimize(speed)] pub(crate) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    #[optimize(speed)] pub(crate) const fn has<const PEERS: usize>(self, peer: Peer<PEERS>) -> bool {
        self.0 & Self::one(peer).0 != 0
    }

    /// Each of them: a step a member, whatever the places for peers are.
    #[optimize(speed)] pub(crate) fn each<const PEERS: usize>(self) -> impl Iterator<Item = Peer<PEERS>> {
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
#[optimize(speed)] pub(crate) const fn at(priority: WmmUserPriority) -> Index<PRIORITIES> {
    Index::of_number(U32::<3>::field::<0>(priority.value() as u32))
}

/// The marks that the network's end makes: for which peers something of each priority waits, and
/// whose change of link was read.
///
/// **Their order.** The network marks what waits for a link behind the mark that it read the
/// link, and the radio takes them the other way round. So with a mark of a new link it has the
/// news that this link was read.
///
/// **That any was made is a mark of its own**, made behind it and taken before all of them. So a pass of the radio that finds it
/// unmade reads no other: a mark whose own is yet to come has its wake behind that.
pub struct Marks<const PEERS: usize> {
    waits: [Latch<Peers>; PRIORITIES],
    read: Latch<Peers>,
    /// The network gives no more places to copy into.
    closed: Latch<Said>,
    any: Latch<Said>,
    /// The links as the network's end read them, which alone has them.
    links: [Option<Link>; PEERS],
    /// What the radio's end knows of them there, which alone has it.
    told: [Told; PEERS],
}

/// Whether a mark that one side makes once was made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Said {
    Nothing,
    It,
}

impl LatchSet for Said {
    fn word(self) -> u32 {
        match self {
            Self::Nothing => 0,
            Self::It => 1,
        }
    }

    fn of_word(word: u32) -> Self {
        match word {
            0 => Self::Nothing,
            _ => Self::It,
        }
    }
}

/// The radio's ends of them.
pub(crate) struct Marked<'p> {
    pub(crate) waits: [LatchTake<'p, Peers>; PRIORITIES],
    pub(crate) read: LatchTake<'p, Peers>,
    pub(crate) closed: LatchTake<'p, Said>,
    pub(crate) any: LatchTake<'p, Said>,
}

/// The network's.
pub(crate) struct Marking<'p> {
    pub(crate) waits: [LatchRaise<'p, Peers>; PRIORITIES],
    pub(crate) read: LatchRaise<'p, Peers>,
    pub(crate) closed: LatchRaise<'p, Said>,
    any: LatchRaise<'p, Said>,
}

impl Marking<'_> {
    /// Say that a mark was made, behind it, and tell the radio.
    #[optimize(speed)] pub(crate) fn told(&self, radio: &impl QueueNotify) {
        self.any.raise(Said::It);
        radio.notify();
    }
}

type RadioMarks<'p, const PEERS: usize> = (Marked<'p>, &'p mut [Told; PEERS]);
type NetworkMarks<'p, const PEERS: usize> = (Marking<'p>, &'p mut [Option<Link>; PEERS]);

impl<const PEERS: usize> Marks<PEERS> {
    /// None is made.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            waits: [const { Latch::new() }; PRIORITIES],
            read: Latch::new(),
            closed: Latch::new(),
            any: Latch::new(),
            links: [None; PEERS],
            told: [Told::All; PEERS],
        }
    }

    /// The two ends, each with what it alone has.
    fn split(&mut self) -> (RadioMarks<'_, PEERS>, NetworkMarks<'_, PEERS>) {
        self.links.fill(None);
        self.told.fill(Told::All);
        let (raise_waits, waits) = Latch::split_each(&mut self.waits);
        let (raise_read, read) = self.read.split();
        let (raise_closed, closed) = self.closed.split();
        let (raise_any, any) = self.any.split();
        (
            (
                Marked {
                    waits,
                    read,
                    closed,
                    any,
                },
                &mut self.told,
            ),
            (
                Marking {
                    waits: raise_waits,
                    read: raise_read,
                    closed: raise_closed,
                    any: raise_any,
                },
                &mut self.links,
            ),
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
/// `N` tells the data's task and `M` the network's: which wake crosses there is the
/// composition's to know, and so is where this lies and where the network runs, `H`.
pub struct Lanes<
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
    down: WakingSpscQueue<Down<B, C, PEERS, MSDU>, LANE, M, Unheard>,
    answers: WakingSpscQueue<Answer<B, PEERS, MSDU>, BUFFERS, N, Unheard>,
    units: WakingSpscQueue<LentData<L, PEERS>, UNITS, Unheard, N>,
    /// Places for the radio to copy into, and those that come back empty; with a frame in it one comes in `down`.
    /// There are `COPIES` of them in all, so each lane has a cell for whichever comes.
    places: WakingSpscQueue<C, COPIES, N, Unheard>,
    empty: WakingSpscQueue<C, COPIES, M, Unheard>,
    /// Tells the radio of the marks.
    marked: N,
    stands: PhantomData<fn() -> H>,
}

/// The places of the two ends, the radio's and the network's, for as long as the lanes are lent.
pub type Places<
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
> = (
    &'p mut MaybeUninit<Radio<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>>,
    &'p mut MaybeUninit<Port<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>>,
);

/// The two ends, each in its place.
pub type Ends<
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
> = (
    &'p mut Radio<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>,
    &'p mut Port<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>,
);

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
> Lanes<B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>
{
    /// Empty lanes. The first two tell the network: of what goes down, and of a place that comes
    /// home empty. The others tell the radio: of answers, of room for a unit, of places to copy
    /// into, and of a mark.
    #[must_use]
    pub const fn new(network: M, home: M, answers: N, room: N, places: N, marked: N) -> Self {
        const {
            if MSDU < LONGEST_PAYLOAD {
                panic!("a packet of the network's fits the buffer that the engine lends");
            }
            if PEERS > 32 {
                panic!("a peer is a bit of one word");
            }
            let words = BUFFERS.saturating_add(PEERS).saturating_add(UNITS);
            if LANE != words.saturating_add(COPIES).saturating_add(1) {
                panic!(
                    "the lane has a cell a buffer, a peer, a unit and a copy, and one for the end"
                );
            }
            if COPIES == 0 || COPIES > u8::MAX as usize {
                panic!(
                    "the engine reads the room for copies as an octet, and loses what cannot be lent without"
                );
            }
            if UNITS == 0 || UNITS > u8::MAX as usize {
                panic!("the engine reads the room for units as an octet, and brings none without");
            }
        }
        Self::of(network, home, answers, room, places, marked)
    }

    /// The same of a lane of any length.
    pub(crate) const fn of(network: M, home: M, answers: N, room: N, places: N, marked: N) -> Self {
        Self {
            down: WakingSpscQueue::with_notifies(network, Unheard),
            answers: WakingSpscQueue::with_notifies(answers, Unheard),
            units: WakingSpscQueue::with_notifies(Unheard, room),
            places: WakingSpscQueue::with_notifies(places, Unheard),
            empty: WakingSpscQueue::with_notifies(home, Unheard),
            marked,
            stands: PhantomData,
        }
    }

    /// The two ends, for `interface`, without a link: what an earlier pair of them knew is over. Each is made in its place, where it stays: what crosses to its
    /// task is the reference.
    pub fn split<'p>(
        &'p mut self,
        marks: &'p mut Marks<PEERS>,
        (radio, port): Places<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H>,
        interface: Interface,
    ) -> Ends<'p, B, L, C, PEERS, MSDU, BUFFERS, UNITS, COPIES, LANE, N, M, H> {
        let (send, receive) = self.down.split();
        let (answer, answers) = self.answers.split();
        let (give, units) = self.units.split();
        let (give_places, places) = self.places.split();
        let (give_empty, empty) = self.empty.split();
        let ((marked, told), (marking, links)) = marks.split();
        let tells = &self.marked;
        (
            Radio::place(
                radio,
                (send, give, give_empty),
                (answers, places),
                (marked, tells, told),
            ),
            Port::place(
                port,
                (receive, units, empty),
                (answer, give_places),
                (marking, tells),
                (interface, links),
            ),
        )
    }
}
