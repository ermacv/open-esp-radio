//! How a granted work ends at its publication.

use oer_portable_time_values::Instant;

use crate::block::Pool;
use crate::dhcp::server::Serves;
use crate::dns::Looks;
use crate::groups::Hears;
use crate::places::Protection;
use crate::serial::Serial;
use crate::tcp::table::{Streams, Which};

use super::Core;
use super::needs::end_waiting;
use super::sockets::{Flow, Outcome, Went};
use super::work::{Grant, Work, WorkId};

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
    /// `grant`'s frame cannot go, since it fits no buffer or no link reaches its station:
    /// its work ends, a datagram as `outcome`, and nothing offers it again. As a commit, this end moves
    /// the next socket's turn past a datagram's socket.
    pub(crate) fn reject(
        &mut self,
        now: Instant,
        grant: &Grant<B>,
        outcome: Outcome,
        pool: &mut Pool<'m, B, SIZE>,
    ) {
        match grant.0.work {
            Work::Reply { serial } => {
                self.replies.retain(|reply| reply.serial != serial);
            }
            // No request left: what waits for this neighbor has its answer, and
            // nothing was accepted to wait for.
            Work::Request { neighbor, serial } => {
                if let Some(address) = self.neighbors.request_refused(neighbor, serial) {
                    end_waiting(&mut self.sockets, address, outcome, pool);
                    self.echoes
                        .take_through(address, |owed| pool.give(owed.block));
                    self.tcp.unreachable(address, pool);
                    self.names.unreachable(now, address);
                    if self.address.dhcp_hop() == Some(address)
                        && let Some(client) = self.address.client_mut()
                        && let Some(owed) = client.owed()
                    {
                        client.refused(now, owed);
                    }
                    self.neighbors_moved();
                }
            }
            Work::Datagram { .. } => self.end_published(grant, outcome, pool),
            Work::Dhcp { serial, .. } => {
                if let Some(client) = self.address.client_mut() {
                    client.refused(now, serial);
                }
                self.forget_unneeded();
            }
            Work::Leasing { serial } => {
                if let Some(server) = self.address.server_mut() {
                    server.refused(serial);
                }
            }
            Work::Echo { serial, .. } => self.end_echo(serial, pool),
            Work::Membership { serial } => self.groups.went(now, serial, &mut self.serial),
            Work::Question { serial, .. } => {
                self.names.refused(now, serial);
                self.names_go_on(now);
            }
            Work::Segment { which, .. } => {
                self.turn_past(which);
                self.tcp.refused(now, which);
            }
        }
    }

    /// The turn after a connection's segment is the next one's.
    fn turn_past(&mut self, which: Which) {
        if let Which::Of { place, .. } = which {
            self.cursor = SOCKETS
                .saturating_add(self.tcp.before(place))
                .wrapping_add(1);
        }
    }

    /// The echo reply of `serial` ends at its publication, taken or refused
    /// for good: its block goes home, and the neighbor it protected may serve
    /// a new send, which [`Self::neighbors_changed`] tells.
    #[cold]
    #[inline(never)]
    fn end_echo(&mut self, serial: Serial, pool: &mut Pool<'m, B, SIZE>) {
        if let Some(owed) = self.echoes.take(serial) {
            pool.give(owed.block);
            self.neighbors_moved();
        }
        self.forget_unneeded();
    }

    /// The port took the client's message of `serial`: its next try comes at
    /// its time.
    #[cold]
    #[inline(never)]
    fn dhcp_sent(&mut self, now: Instant, serial: Serial) {
        if let Some(client) = self.address.client_mut() {
            client.sent(now, serial);
        }
        self.forget_unneeded();
    }

    /// `grant`'s producer declined its fill: the work ends
    /// [`Outcome::Declined`], and, as a reject, the next socket's turn moves
    /// past its socket. Only a declared work's frame has a producer's fill.
    #[cold]
    #[inline(never)]
    pub(crate) fn decline(&mut self, grant: &Grant<B>, pool: &mut Pool<'m, B, SIZE>) {
        self.end_published(grant, Outcome::Declined, pool);
    }

    /// End `grant`'s datagram as `outcome` at its publication, which moves
    /// the next socket's turn past its socket.
    fn end_published(&mut self, grant: &Grant<B>, outcome: Outcome, pool: &mut Pool<'m, B, SIZE>) {
        let Work::Datagram {
            socket,
            place,
            serial,
            ..
        } = grant.0.work
        else {
            return;
        };
        let index = socket.within::<SOCKETS>();
        self.cursor = index.get().wrapping_add(1);
        let places = &mut index.slot(&mut self.sockets).places;
        if places.end(place, serial, outcome, pool) == Some(Protection::Ended) {
            self.neighbors_moved();
        }
        self.forget_unneeded();
    }

    /// The granted work's frame was written: it is the port's from now on. A
    /// datagram ends `Accepted` here, its place free, and comes back with what
    /// named it: its one end, told at once.
    pub(crate) fn commit(
        &mut self,
        now: Instant,
        grant: &Grant<B>,
        pool: &mut Pool<'m, B, SIZE>,
    ) -> Option<Went<T, CREDITS>> {
        match grant.0.work {
            Work::Reply { serial } => {
                self.replies.retain(|reply| reply.serial != serial);
            }
            Work::Request { neighbor, serial } => {
                self.neighbors.request_accepted(neighbor, serial, now);
            }
            Work::Dhcp { serial, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.dhcp_sent(now, serial);
            }
            Work::Leasing { serial } => {
                self.identification = self.identification.wrapping_add(1);
                if let Some(server) = self.address.server_mut() {
                    server.went(now, serial);
                }
            }
            Work::Membership { serial } => {
                self.identification = self.identification.wrapping_add(1);
                self.groups.went(now, serial, &mut self.serial);
            }
            Work::Echo { serial, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.end_echo(serial, pool);
            }
            Work::Question { serial, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.names.went(now, serial);
                self.forget_unneeded();
            }
            Work::Segment { which, .. } => {
                self.identification = self.identification.wrapping_add(1);
                self.turn_past(which);
                // Written or not, the port has it: what did not go is what
                // the air lost, and its timer sends it again.
                self.tcp.went(now, which);
                self.forget_unneeded();
            }
            Work::Datagram {
                socket,
                place,
                serial,
                ..
            } => {
                let index = socket.within::<SOCKETS>();
                self.cursor = index.get().wrapping_add(1);
                self.identification = self.identification.wrapping_add(1);
                let places = &mut index.slot(&mut self.sockets).places;
                let (protection, whose) = places.accepted(place, serial, pool)?;
                if protection == Protection::Ended {
                    self.neighbors_moved();
                }
                return Some(Went {
                    work: WorkId { serial, place },
                    flow: Flow::socket(socket),
                    whose,
                });
            }
        }
        None
    }
}
