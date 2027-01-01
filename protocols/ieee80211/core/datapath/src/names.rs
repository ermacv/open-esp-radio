//! The names of peers. A peer has one name over the whole radio ([`Peer`]), by which the
//! queues, the port's lists and the network know it; and it is a peer of one
//! interface, which names it among its own ([`PeerOf`]). An interface's tables, and the views
//! its controller acts through, take that name alone, so a client's given to a station does
//! not build.
//!
//! An access point's group is a peer of the radio too: frames to it wait, are lent buffers and
//! take their turn of the air as anybody's. It is no client, so no [`PeerOf`] names it.
//!
//! The station's one peer lies first among the radio's, then an access point's clients, and its
//! group last. From an interface's name to the radio's goes [`PeerOf::peer`]; back goes one
//! function an installation, [`PeerOf::alone`] of a station, [`Member::of`] of an access point
//! and [`Whose::of`] of both, each of which has an answer for every peer.

use core::marker::PhantomData;

use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{AccessPoint, InterfaceRole, Station, VifRole};
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};

use crate::engine::Peer;
use crate::queues::QueueId;

/// One of the `COUNT` peers of an interface of role `I`.
pub struct PeerOf<I, const COUNT: usize>(Index<COUNT>, PhantomData<fn() -> I>);

/// One of an access point's `CLIENTS` clients.
pub type Client<const CLIENTS: usize> = PeerOf<AccessPoint, CLIENTS>;

impl<I, const COUNT: usize> Clone for PeerOf<I, COUNT> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<I, const COUNT: usize> Copy for PeerOf<I, COUNT> {}
impl<I, const COUNT: usize> PartialEq for PeerOf<I, COUNT> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<I, const COUNT: usize> Eq for PeerOf<I, COUNT> {}
impl<I, const COUNT: usize> core::fmt::Debug for PeerOf<I, COUNT> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("PeerOf").field(&self.0.get()).finish()
    }
}

#[cfg(test)]
impl<const CLIENTS: usize> Client<CLIENTS> {
    /// The client at `index`, when the access point has it.
    pub(crate) const fn new(index: u8) -> Option<Self> {
        match Index::try_from_byte(index) {
            Some(index) => Some(Self(index, PhantomData)),
            None => None,
        }
    }
}

impl PeerOf<Station, 1> {
    /// A station's one peer: its access point.
    pub(crate) const ACCESS_POINT: Self = Self(Index::FIRST, PhantomData);

    /// The peer `peer` is of an installation of a station alone.
    pub const fn alone(peer: Peer<1>) -> Self {
        Self(peer.index(), PhantomData)
    }
}

impl<I: InterfaceRole, const COUNT: usize> PeerOf<I, COUNT> {
    /// The role of its interface.
    pub(crate) const fn role(self) -> VifRole {
        I::ROLE
    }

    /// Its name over a radio of `PEERS` peers.
    pub fn peer<const PEERS: usize>(self) -> Peer<PEERS> {
        let first = const {
            match I::ROLE {
                VifRole::Station if COUNT <= PEERS => 0,
                // Behind the clients lies the group.
                VifRole::AccessPoint if COUNT < PEERS => PEERS - COUNT - 1,
                VifRole::Station | VifRole::AccessPoint => {
                    panic!("an interface's peers are of the radio's")
                }
            }
        };
        // Below `PEERS`: the index is below `COUNT`.
        Peer::of_index(Index::residue(self.0.get().wrapping_add(first)))
    }

    /// The peer at `index` of the interface's tables, its controller's too: an access point's
    /// machine numbers its clients so.
    pub const fn of_index(index: Index<COUNT>) -> Self {
        Self(index, PhantomData)
    }

    /// Its index in the interface's tables.
    pub const fn index(self) -> Index<COUNT> {
        self.0
    }

    /// Every peer of the interface, in their order. No pass goes over them: it asks those that have a
    /// link.
    pub(crate) fn every() -> impl Iterator<Item = Self> {
        Index::every().map(|peer| {
            whole_table();
            Self::of_index(peer)
        })
    }

    /// Its queue of `tid`.
    pub const fn queue(self, tid: WmmUserPriority) -> QueueOf<I, COUNT> {
        QueueOf { peer: self, tid }
    }
}

/// A queue of one of the `COUNT` peers of an interface of role `I`.
pub struct QueueOf<I, const COUNT: usize> {
    peer: PeerOf<I, COUNT>,
    tid: WmmUserPriority,
}

impl<I, const COUNT: usize> Clone for QueueOf<I, COUNT> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<I, const COUNT: usize> Copy for QueueOf<I, COUNT> {}
impl<I, const COUNT: usize> core::fmt::Debug for QueueOf<I, COUNT> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("QueueOf")
            .field("peer", &self.peer)
            .field("tid", &self.tid)
            .finish()
    }
}

impl QueueOf<Station, 1> {
    /// The queue of `tid` of a station's one peer.
    pub const fn of_tid(tid: WmmUserPriority) -> Self {
        PeerOf::ACCESS_POINT.queue(tid)
    }

    /// The queue `queue` is of an installation of a station alone.
    pub const fn alone(queue: QueueId<1>) -> Self {
        PeerOf::alone(queue.peer()).queue(queue.tid())
    }
}

impl<I: InterfaceRole, const COUNT: usize> QueueOf<I, COUNT> {
    pub const fn peer(self) -> PeerOf<I, COUNT> {
        self.peer
    }

    pub const fn tid(self) -> WmmUserPriority {
        self.tid
    }

    pub(crate) fn category(self) -> WmmAccessCategory {
        self.tid.access_category()
    }

    /// Its name over a radio of `PEERS` peers.
    pub fn id<const PEERS: usize>(self) -> QueueId<PEERS> {
        QueueId::new(self.peer.peer(), self.tid)
    }
}

/// A step of a walk over every place of a table of peers, which the test of a pass counts.
pub(crate) fn whole_table() {
    #[cfg(test)]
    tests::STEPS.with(|steps| steps.set(steps.get().wrapping_add(1)));
}

/// A set of places of a table of `COUNT` peers, a bit each. A walk over it costs what lies in it and
/// not what the table has places for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeerSet<const COUNT: usize>(u32);

impl<const COUNT: usize> PeerSet<COUNT> {
    pub(crate) const EMPTY: Self = {
        if COUNT > u32::BITS as usize {
            panic!("a table of peers has a bit a place in one word");
        }
        Self(0)
    };

    /// Every place of the table.
    pub(crate) const ALL: Self = {
        let Self(none) = Self::EMPTY;
        // The table has a place, or no index of it is made.
        Self(!none >> (u32::BITS as usize - COUNT))
    };

    /// Those whose bit of `bits` is set, of the places of the table alone.
    pub(crate) const fn from_bits(bits: u32) -> Self {
        let Self(every) = Self::ALL;
        Self(bits & every)
    }

    fn bit(place: Index<COUNT>) -> u32 {
        1_u32.wrapping_shl(u32::from(place.to_u8()))
    }

    pub(crate) fn insert(&mut self, place: Index<COUNT>) {
        self.0 |= Self::bit(place);
    }

    pub(crate) fn remove(&mut self, place: Index<COUNT>) {
        self.0 &= !Self::bit(place);
    }

    pub(crate) fn has(self, place: Index<COUNT>) -> bool {
        self.0 & Self::bit(place) != 0
    }

    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Those of either.
    pub(crate) const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Those of both.
    pub(crate) const fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Those that `other` has not.
    pub(crate) const fn less(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// The places, in their order. Each step takes out the very bit that it found, so the walk ends
    /// whatever the word holds.
    pub(crate) fn each(self) -> impl Iterator<Item = Index<COUNT>> {
        let mut left = self;
        core::iter::from_fn(move || {
            let first = left.first()?;
            left = left.less(left.lowest());
            Some(first)
        })
    }

    /// The set of its first alone. Without it a set has one less, whatever its word holds: so a walk
    /// that takes it out ends.
    pub(crate) const fn lowest(self) -> Self {
        Self(self.0 & self.0.wrapping_neg())
    }

    /// The first of them.
    pub(crate) fn first(self) -> Option<Index<COUNT>> {
        // Below `COUNT`: no other bit is set.
        let place = usize::try_from(self.0.trailing_zeros()).unwrap_or(0);
        (!self.is_empty()).then(|| Index::residue(place))
    }
}

/// Whom a peer of a radio is that is an access point of `CLIENTS` clients.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Member<const CLIENTS: usize> {
    Client(Client<CLIENTS>),
    /// The group: everybody who is associated.
    Group,
}

impl<const CLIENTS: usize> Member<CLIENTS> {
    /// Whom `peer` is.
    pub fn of<const PEERS: usize>(peer: Peer<PEERS>) -> Self {
        const {
            if PEERS != CLIENTS + 1 {
                panic!("the radio's peers are the clients and the group");
            }
        }
        Self::behind(peer.to_u8())
    }

    /// Whom the peer is that has `before` of them before it.
    const fn behind(before: u8) -> Self {
        match Index::try_from_byte(before) {
            Some(client) => Self::Client(PeerOf::of_index(client)),
            None => Self::Group,
        }
    }
}

/// An access point's group over a radio of `PEERS` peers: the last of them.
pub fn group<const PEERS: usize>() -> Peer<PEERS> {
    Peer::of_index(Index::residue(PEERS.wrapping_sub(1)))
}

/// Whose a peer of a radio is that is a station and an access point of `CLIENTS` clients.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Whose<const CLIENTS: usize> {
    /// The station's.
    Station(PeerOf<Station, 1>),
    /// The access point's: a client, or the group.
    AccessPoint(Member<CLIENTS>),
}

impl<const CLIENTS: usize> Whose<CLIENTS> {
    /// Whose `peer` is.
    pub fn of<const PEERS: usize>(peer: Peer<PEERS>) -> Self {
        const {
            if PEERS != CLIENTS + 2 {
                panic!("the radio's peers are the station's one, the clients and the group");
            }
        }
        match peer.to_u8().checked_sub(1) {
            None => Self::Station(PeerOf::ACCESS_POINT),
            Some(before) => Self::AccessPoint(Member::behind(before)),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    extern crate std;
    use super::*;
    use core::cell::Cell;

    std::thread_local! {
        /// The steps of this test's walks over whole tables of peers.
        pub(crate) static STEPS: Cell<usize> = const { Cell::new(0) };
    }

    #[test]
    fn a_set_of_peers_gives_what_was_put_in_and_in_its_order() {
        let at = |place| Index::<32>::residue(place);
        let mut set = PeerSet::<32>::EMPTY;
        assert!(set.is_empty());
        for place in [31, 4, 0, 17, 4] {
            set.insert(at(place));
        }
        assert!(set.each().eq([0, 4, 17, 31].map(at)));
        set.remove(at(17));
        set.remove(at(5));
        assert!(set.has(at(4)) && !set.has(at(17)));
        let mut other = PeerSet::EMPTY;
        other.insert(at(4));
        other.insert(at(9));
        assert!(set.and(other).each().eq([at(4)]));
        assert!(set.or(other).each().eq([0, 4, 9, 31].map(at)));
        assert!(set.less(other).each().eq([0, 31].map(at)));
        assert_eq!(PeerSet::<32>::ALL.each().count(), 32);
        assert!(PeerSet::<3>::ALL.each().eq(Index::every()));
    }

    /// A walk over a full set, of a table of any size, has as many steps as the set has bits.
    #[test]
    fn a_walk_has_as_many_steps_as_its_set_has_bits() {
        fn walk<const COUNT: usize>() {
            // One step more would show a walk that goes on.
            let steps = PeerSet::<COUNT>::ALL.each().take(COUNT + 1);
            assert!(steps.eq(Index::every()), "{COUNT} places");
            // Bits that no place has end it too.
            let bits = PeerSet::<COUNT>(u32::MAX).each().take(33).count();
            assert_eq!(bits, 32, "{COUNT} places");
        }
        walk::<1>();
        walk::<5>();
        walk::<17>();
    }

    #[test]
    fn a_peers_two_names_lead_to_each_other() {
        for peer in Peer::<5>::every() {
            let back = match Whose::<3>::of(peer) {
                Whose::Station(own) => own.peer(),
                Whose::AccessPoint(Member::Client(client)) => client.peer(),
                Whose::AccessPoint(Member::Group) => group(),
            };
            assert_eq!(back, peer);
        }
        for peer in Peer::<4>::every() {
            let back = match Member::<3>::of(peer) {
                Member::Client(client) => client.peer(),
                Member::Group => group(),
            };
            assert_eq!(back, peer);
        }
        let mut peers = Peer::<5>::every();
        let first = peers.next().unwrap();
        assert_eq!(Whose::<3>::of(first), Whose::Station(PeerOf::ACCESS_POINT));
        let last = peers.last().unwrap();
        assert_eq!(Whose::<3>::of(last), Whose::AccessPoint(Member::Group));
        for client in Client::<4>::every() {
            assert_eq!(Client::of_index(client.index()), client);
        }
    }
}
