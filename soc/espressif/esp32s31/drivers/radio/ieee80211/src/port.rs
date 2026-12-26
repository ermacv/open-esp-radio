//! The port's receive side over whoever serves its ring ([`RingServer`]).

use core::future::poll_fn;
use core::task::{Context, Poll};

use oer_protocols_ieee80211_contracts_lower_mac::{Rest, Signal};

use crate::{
    KeeperRing, PortEnds,
    server::{Ended, Ending, RingServer},
};

/// The port's receive side: the ring's server and the port's ends of the queues. It stays in its
/// owner's place.
pub struct Receive<
    V: RingServer<L, DOWN, PLACES>,
    const L: usize,
    const DOWN: usize,
    const PLACES: usize,
> where
    <V::Ring as KeeperRing>::Spares: 'static,
{
    server: V,
    /// The port's ends; the units down are its reader's to take and give
    /// back while the port runs.
    pub ends: PortEnds<<V::Ring as KeeperRing>::Spares, L, DOWN, PLACES>,
}

impl<V: RingServer<L, DOWN, PLACES>, const L: usize, const DOWN: usize, const PLACES: usize>
    Receive<V, L, DOWN, PLACES>
where
    <V::Ring as KeeperRing>::Spares: 'static,
{
    /// The receive side over the ring's server and the port's ends.
    pub const fn new(
        server: V,
        ends: PortEnds<<V::Ring as KeeperRing>::Spares, L, DOWN, PLACES>,
    ) -> Self {
        Self { server, ends }
    }

    /// The start over the published ring, its walker enabled: its server started with it (the
    /// acceptance point). The handler's line is closed until behind it
    /// ([`MacSeen::listen`](crate::MacSeen::listen)): the handler has nobody to pend before. Refuses
    /// nothing. The port makes a round after it.
    pub fn start(
        &mut self,
        at: V::Resting,
        ring: V::Ring,
        walker: <V::Ring as KeeperRing>::Enabled,
        hart: &V::Hart,
    ) -> V::Serving {
        self.server.start(at, ring, walker, hart)
    }

    /// Before the port takes units down ([`RingServer::serve`]).
    pub fn serve(&self, serving: &mut V::Serving) {
        self.server.serve(serving);
    }

    /// Spares or places went up ([`RingServer::went_up`]).
    pub fn went_up(&self, serving: &V::Serving, hart: &V::Hart) -> Rest {
        self.server.went_up(serving, hart)
    }

    /// Whether the ring's walk asks for the stop ([`RingServer::needs_stop`]).
    pub fn needs_stop(&mut self, serving: &mut V::Serving) -> Signal {
        self.server.needs_stop(serving)
    }

    /// The stop, behind the handler's closed line: the ring's
    /// service ended, then what it had sent down brought home unread. Refuses nothing. A service
    /// whose end is waited for is polled to it ([`Self::poll_ended`]).
    pub fn stop(
        &mut self,
        serving: V::Serving,
        hart: &V::Hart,
    ) -> Ending<Ended<V::Resting, V::Ring>, V::Stops> {
        let stopping = self.server.stop(serving, hart);
        if let Ending::Ended(_) = &stopping {
            self.ends.bring_home();
        }
        stopping
    }

    /// The end of a service whose stop is under way, and what it had sent down brought home.
    pub fn poll_ended(
        &mut self,
        stops: &V::Stops,
        hart: &V::Hart,
        cx: &mut Context<'_>,
    ) -> Poll<Ended<V::Resting, V::Ring>> {
        let ended = self.server.poll_ended(stops, hart, cx);
        if ended.is_ready() {
            self.ends.bring_home();
        }
        ended
    }

    /// [`Self::stop`] to its end, for a composition that has nothing else to do meanwhile.
    pub async fn stopped(
        &mut self,
        serving: V::Serving,
        hart: &V::Hart,
    ) -> Ended<V::Resting, V::Ring> {
        match self.stop(serving, hart) {
            Ending::Ended(ended) => ended,
            Ending::Waits(stops) => poll_fn(|cx| self.poll_ended(&stops, hart, cx)).await,
        }
    }
}

#[cfg(test)]
mod tests;
