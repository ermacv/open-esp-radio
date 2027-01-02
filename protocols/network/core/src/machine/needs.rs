//! Which neighbors the work that waits needs, and for whom one may be asked.

use oer_protocols_network_wire::address::Ipv4Address;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;

use crate::block::Pool;
use crate::dhcp::server::Serves;
use crate::dns::Looks;
use crate::echo::Echoes;
use crate::groups::Hears;
use crate::neighbor::{Look, NeighborWrites, Neighbors};
use crate::places::Places;
use crate::serial::Serials;
use crate::tcp::connection::Works;
use crate::tcp::noted::Has;
use crate::tcp::table::Streams;

use super::Core;
use super::address::Address;
use super::sockets::{Outcome, Socket};

/// End every datagram that waits for `address` as `outcome`, its block home.
pub(super) fn end_waiting<
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
>(
    sockets: &mut [Occupied<'m, Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>>],
    address: Ipv4Address,
    outcome: Outcome,
    pool: &mut Pool<'m, B, SIZE>,
) {
    for socket in sockets {
        socket.places.end_through(address, outcome, pool);
    }
}

/// What data protects in the neighbor table: the neighbors of datagrams, of
/// echo replies and of connections.
pub(super) struct DataNeeds<
    's,
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T,
    X,
    N,
> {
    pub(super) sockets:
        [&'s [Occupied<'m, Socket<'m, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T>>]; 2],
    /// The places of the socket that is written beside this, which is not among those.
    pub(super) apart: Option<&'s Places<'m, B, SIZE, CREDITS, NEIGHBORS, T>>,
    pub(super) echoes: &'s Echoes<'m, B, SIZE>,
    pub(super) connections: &'s X,
    pub(super) names: &'s N,
}

impl<
    'm,
    B,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    X: Streams<'m, B, SIZE>,
    N: Looks,
> DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N>
{
    /// Whether something goes through `address`, whose entry is `at`, now or later: a connection
    /// keeps its neighbor's entry for as long as it lasts.
    pub(super) fn keeps(&self, at: Option<Index<NEIGHBORS>>, address: Ipv4Address) -> bool {
        self.packets(at, address) || self.streams(address, |_| true)
    }

    /// Whether something waits to go through `address`, whose entry is `at`: a connection at rest
    /// asks for nobody.
    pub(super) fn asks(&self, at: Option<Index<NEIGHBORS>>, address: Ipv4Address) -> bool {
        self.packets(at, address) || self.streams(address, |works| works == Works::Now)
    }

    /// Of the datagrams each protects the entry that it goes through, so without one there is none.
    fn packets(&self, at: Option<Index<NEIGHBORS>>, address: Ipv4Address) -> bool {
        let of_a_socket = at.is_some_and(|at| {
            let sockets = self.sockets.iter().copied().flatten();
            self.apart.is_some_and(|places| places.needs(at))
                || sockets.into_iter().any(|it| it.places.needs(at))
        });
        of_a_socket || self.echoes.needs(address) || self.names.needs(address) == Has::Something
    }

    fn streams(&self, address: Ipv4Address, counts: impl Fn(Works) -> bool) -> bool {
        (0..self.connections.places())
            .filter_map(|nth| self.connections.hop(self.connections.place(nth)?))
            .any(|(hop, works)| hop == address && counts(works))
    }
}

/// [`Core::data_may_resolve`], of what the core has.
pub(super) fn may_resolve<
    'm,
    B,
    S: Serves,
    const NEIGHBORS: usize,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    T: Copy,
    X: Streams<'m, B, SIZE>,
    N: Looks,
>(
    address: &Address<S>,
    neighbors: &Neighbors<NEIGHBORS>,
    needs: &DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N>,
    hop: Ipv4Address,
) -> bool {
    if address.client().is_none() || needs.keeps(neighbors.place_of(hop), hop) {
        return true;
    }
    neighbors.count(|at, address| needs.keeps(Some(at), address)) < NEIGHBORS.saturating_sub(1)
}

/// [`Core::resolve_for_data`], of what the core has.
pub(super) fn resolve<
    'm,
    B,
    S: Serves,
    const NEIGHBORS: usize,
    const SIZE: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    T: Copy,
    X: Streams<'m, B, SIZE>,
    N: Looks,
>(
    address: &Address<S>,
    (neighbors, serial): (&mut Neighbors<NEIGHBORS>, &mut Serials),
    needs: &DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N>,
    (now, hop): (Instant, Ipv4Address),
) -> Look<NEIGHBORS> {
    if !may_resolve(address, neighbors, needs, hop) {
        return Look::Full;
    }
    let dhcp = address.dhcp_hop();
    neighbors.resolve(now, hop, serial.next(), |at, address| {
        needs.keeps(Some(at), address) || dhcp == Some(address)
    })
}

impl<
    'm,
    B,
    const SIZE: usize,
    const SOCKETS: usize,
    const CREDITS: usize,
    const RECEIVED: usize,
    const NEIGHBORS: usize,
    T: Copy,
    S: Serves,
    X: Streams<'m, B, SIZE>,
    N: Looks,
    G: Hears,
> Core<'m, B, SIZE, SOCKETS, CREDITS, RECEIVED, NEIGHBORS, T, S, X, N, G>
{
    /// Whether data may protect `hop`'s neighbor entry: with a DHCP client,
    /// data and echo replies protect at most all entries but one, so a
    /// renewal always finds one, RFC 2131, 4.4.5's unicast. What counts is
    /// the protection a send acquires, not the entry's presence: an entry
    /// data protects already stays its own, cached or expired, and one that
    /// is merely cached costs a place like any other.
    pub(super) fn data_may_resolve(&self, hop: Ipv4Address) -> bool {
        may_resolve(&self.address, &self.neighbors, &self.data_needs(), hop)
    }

    pub(super) const fn data_needs(
        &self,
    ) -> DataNeeds<'_, 'm, B, SIZE, CREDITS, RECEIVED, NEIGHBORS, T, X, N> {
        DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        }
    }

    /// Resolve `hop` for data, within the control reserve.
    pub(super) fn resolve_for_data(&mut self, now: Instant, hop: Ipv4Address) -> Look<NEIGHBORS> {
        let needs = DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        };
        let resolving = (&mut *self.neighbors, &mut self.serial);
        resolve(&self.address, resolving, &needs, (now, hop))
    }

    /// Something that may have freed a neighbor entry for a new send.
    pub(super) fn neighbors_moved(&mut self) {
        self.neighbor_changes = self.neighbor_changes.wrapping_add(1);
    }

    /// A wrapping count that moves whenever a neighbor entry may have become
    /// free for a new send: an ARP answer, an entry asked for again past its
    /// life, a resolution given up or refused, and every end of running work
    /// that held a neighbor (a commit, a reject, a decline, a withdrawal, a
    /// close, an eviction, `Unreachable`, an echo reply's end, a connection's
    /// end, an address change). A waiter for
    /// [`SendRefusal::NeighborsFull`] keeps the value it saw; reading it
    /// resets nothing.
    pub const fn neighbors_changed(&self) -> u32 {
        self.neighbor_changes
    }

    pub(super) fn forget_unneeded(&mut self) {
        let needs = DataNeeds {
            sockets: [&self.sockets, &[]],
            apart: None,
            echoes: &self.echoes,
            connections: &self.tcp,
            names: &self.names,
        };
        let dhcp = self.address.dhcp_hop();
        self.neighbors
            .forget_unneeded(|at, address| needs.keeps(Some(at), address) || dhcp == Some(address));
    }

    /// The writes of its neighbors until now.
    pub(crate) fn neighbor_writes(&self) -> NeighborWrites {
        self.neighbors.writes()
    }
}
