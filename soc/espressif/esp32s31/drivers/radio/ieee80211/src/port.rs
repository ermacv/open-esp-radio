//! The port's receive side over whoever serves its ring ([`RingServer`]): its start and its stop
//! around the MAC bank's mask.

use oer_protocols_ieee80211_contracts_lower_mac::{Rest, Signal};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::init::MacInterruptMask;

use crate::{
    BankEnable, KeeperRing, MacSeen, Masked, PortEnds, Unmasked,
    server::{Ended, RingServer},
};

/// The receive side at work: the MAC bank unmasked, the ring served. The fields are the port's:
/// only its operations take them.
#[must_use = "a receive side at work is ended by the port's stop"]
pub struct Running<'e, E: BankEnable, W> {
    unmasked: Unmasked<'e, E>,
    serving: W,
}

/// What the port's stop gives back: the bank masked, and what the ring's server ended with.
pub struct Stopped<'e, E: BankEnable, A, R: KeeperRing> {
    /// The bank, masked.
    pub bank: Masked<'e, E>,
    /// The server at rest, the ring with the walker's edge, what was served and how it ended.
    pub ended: Ended<A, R>,
}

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
    /// acceptance point), what the handler latched in an ended run let go (`seen`), then the bank's
    /// mask published. The bank is masked since before the MAC's cold preparation: the handler has
    /// nobody to pend until here. Refuses nothing. The port makes a round after it.
    pub fn start<'e, E: BankEnable<Mask = MacInterruptMask>>(
        &mut self,
        at: V::Resting,
        ring: V::Ring,
        walker: <V::Ring as KeeperRing>::Enabled,
        (bank, seen): (Masked<'e, E>, &mut MacSeen),
        mask: MacInterruptMask,
        hart: &V::Hart,
    ) -> Running<'e, E, V::Serving> {
        let serving = self.server.start(at, ring, walker, hart);
        seen.begin();
        let unmasked = bank.publish(mask);
        Running { unmasked, serving }
    }

    /// Before the port takes units down ([`RingServer::serve`]).
    pub fn serve<E: BankEnable>(&self, running: &mut Running<'_, E, V::Serving>) {
        self.server.serve(&mut running.serving);
    }

    /// Spares or places went up ([`RingServer::went_up`]).
    pub fn went_up<E: BankEnable>(
        &self,
        running: &Running<'_, E, V::Serving>,
        hart: &V::Hart,
    ) -> Rest {
        self.server.went_up(&running.serving, hart)
    }

    /// Whether the ring's walk asks for the stop ([`RingServer::needs_stop`]).
    pub fn needs_stop<E: BankEnable>(
        &mut self,
        running: &mut Running<'_, E, V::Serving>,
    ) -> Signal {
        self.server.needs_stop(&mut running.serving)
    }

    /// The stop: the bank masked first, then the ring's service ended, then what it had sent down
    /// brought home unread. Refuses nothing, and leaves nothing for its caller to remember.
    pub async fn stop<'e, E: BankEnable>(
        &mut self,
        running: Running<'e, E, V::Serving>,
        hart: &V::Hart,
    ) -> Stopped<'e, E, V::Resting, V::Ring> {
        let Running { unmasked, serving } = running;
        let bank = unmasked.mask();
        let ended = self.server.stop(serving, hart).await;
        self.ends.bring_home();
        Stopped { bank, ended }
    }
}

#[cfg(test)]
mod tests;
