//! The names of peers. A peer has one name over the whole radio ([`Peer`]), by which the
//! queues, the port's lists, the network and the rate policy know it; and it is a peer of one
//! interface, which names it among its own ([`PeerOf`]). An interface's tables, and the views
//! its controller acts through, take that name alone, so a client's given to a station does
//! not build.
//!
//! The station's one peer lies first among the radio's, an access point's clients last. From
//! an interface's name to the radio's goes [`PeerOf::peer`]; back goes one function an
//! installation, [`PeerOf::alone`] of one interface and [`Whose::of`] of both, each of
//! which has an answer for every peer.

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
}

impl<I: InterfaceRole, const COUNT: usize> PeerOf<I, COUNT> {
    /// Its name over a radio of `PEERS` peers.
    pub fn peer<const PEERS: usize>(self) -> Peer<PEERS> {
        let first = const {
            if COUNT > PEERS {
                panic!("an interface's peers are of the radio's");
            }
            match I::ROLE {
                VifRole::Station => 0,
                VifRole::AccessPoint => PEERS - COUNT,
            }
        };
        // Below `PEERS`: the index is below `COUNT`.
        Peer::of_index(Index::residue(self.0.get().wrapping_add(first)))
    }

    /// The peer `peer` is of an installation of this interface alone.
    pub fn alone(peer: Peer<COUNT>) -> Self {
        Self(peer.index(), PhantomData)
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

    /// Every peer of the interface, in their order.
    pub(crate) fn every() -> impl Iterator<Item = Self> {
        Index::every().into_iter().map(Self::of_index)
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
}

impl<I: InterfaceRole, const COUNT: usize> QueueOf<I, COUNT> {
    /// The queue `queue` is of an installation of this interface alone.
    pub fn alone(queue: QueueId<COUNT>) -> Self {
        PeerOf::alone(queue.peer()).queue(queue.tid())
    }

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

/// Whose a peer of a radio is that is a station and an access point of `CLIENTS` clients.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Whose<const CLIENTS: usize> {
    /// The station's.
    Station(PeerOf<Station, 1>),
    /// The access point's: a client.
    AccessPoint(Client<CLIENTS>),
}

impl<const CLIENTS: usize> Whose<CLIENTS> {
    /// Whose `peer` is.
    pub fn of<const PEERS: usize>(peer: Peer<PEERS>) -> Self {
        const {
            if PEERS != CLIENTS + 1 {
                panic!("the radio's peers are the station's one and the clients");
            }
        }
        // Behind the station's peer lie the clients, `CLIENTS` of them.
        match peer.index().get().checked_sub(1) {
            None => Self::Station(PeerOf::ACCESS_POINT),
            Some(client) => Self::AccessPoint(PeerOf::of_index(Index::residue(client))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peers_two_names_lead_to_each_other() {
        for peer in Peer::<4>::every() {
            let back = match Whose::<3>::of(peer) {
                Whose::Station(own) => own.peer(),
                Whose::AccessPoint(client) => client.peer(),
            };
            assert_eq!(back, peer);
        }
        assert_eq!(
            Whose::<3>::of(Peer::<4>::every().next().unwrap()),
            Whose::Station(PeerOf::ACCESS_POINT)
        );
        for client in Client::<4>::every() {
            assert_eq!(Client::alone(client.peer()), client);
            assert_eq!(Client::of_index(client.index()), client);
        }
    }
}
