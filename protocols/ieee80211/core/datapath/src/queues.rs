//! The MAC's transmit queues: one logical queue per radio peer and TID,
//! over one bounded pool of the network's MSDUs. The network's queue is
//! only their transport: the MAC takes what it published at once, so a
//! queue that cannot go on keeps its own MSDUs and holds no other's.
//!
//! The MAC chooses the queue the next transmission starts from: the highest
//! access category any ready queue holds; of the peers with a ready queue of
//! it, the one that had the least air; and of that peer's queues of it, the
//! one that had the least air. Several TIDs of one peer earn it no more air
//! than one. A queue is ready while it holds an MSDU and waits for nothing
//! ([`TxQueues::block`]). Each attempt that ended is charged once, whole, to
//! its queue and its peer. A transmission of one queue is the quantum.
//!
//! The pool holds every MSDU the network can have out: its buffers bound
//! it. An MSDU the pool cannot take stays in the network's queue.

use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{TxEstimate, TxQueue, TxQueuePlace};
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};

use crate::engine::Peer;

/// One MSDU from the network: the network's handle of its memory, the
/// length of its Ethernet frame and its user priority.
#[derive(Debug, Eq, PartialEq)]
pub struct OutboundMsdu<M> {
    /// The network's handle of the memory holding it.
    pub memory: M,
    /// The length of its Ethernet frame.
    pub length: usize,
    /// Its user priority.
    pub priority: WmmUserPriority,
}

/// No place: the end of a list.
const END: u8 = u8::MAX;
/// The bits of a TID in a queue's position.
const TID_BITS: u32 = 3;
/// TIDs, hence queues, of one peer.
const TIDS: usize = 1 << TID_BITS;
/// The positions a mask's lowest set bit has: a bit of a `u128`, or 128
/// for an empty mask.
const POSITIONS: usize = 129;

/// One logical queue: a peer's TID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueId<const PEERS: usize> {
    peer: Peer<PEERS>,
    tid: WmmUserPriority,
}

impl<const PEERS: usize> QueueId<PEERS> {
    /// The queues of `PEERS` peers: a TID's each.
    pub const COUNT: usize = PEERS * TIDS;

    /// `peer`'s queue of `tid`.
    pub const fn new(peer: Peer<PEERS>, tid: WmmUserPriority) -> Self {
        Self { peer, tid }
    }

    pub const fn peer(self) -> Peer<PEERS> {
        self.peer
    }

    pub const fn tid(self) -> WmmUserPriority {
        self.tid
    }

    /// `peer`'s queues of `category`.
    pub fn of_category(
        peer: Peer<PEERS>,
        category: WmmAccessCategory,
    ) -> impl Iterator<Item = Self> {
        WmmUserPriority::ALL
            .into_iter()
            .filter(move |tid| tid.access_category() == category)
            .map(move |tid| Self { peer, tid })
    }

    /// The TID as an index of a peer's queues.
    fn tid_index(self) -> Index<TIDS> {
        Index::residue(usize::from(self.tid.value()))
    }

    /// The queue's position in the masks: its peer's eight bits, then its
    /// TID's. Every queue of `PEERS` peers has a bit of a `u128`, or the
    /// queues refuse to build.
    fn position(self) -> u32 {
        const {
            if PEERS == 0 || PEERS * TIDS > 128 {
                panic!("one to sixteen peers: a queue is a bit of a u128");
            }
        };
        u32::from(self.peer.to_u8()).wrapping_shl(TID_BITS) | u32::from(self.tid.value())
    }

    /// `table`'s entry of this queue.
    fn read<T: Copy>(self, table: &[[T; TIDS]; PEERS]) -> T {
        self.tid_index().read(self.peer.entry(table))
    }

    fn slot<T>(self, table: &mut [[T; TIDS]; PEERS]) -> &mut T {
        self.tid_index().slot(self.peer.slot(table))
    }

    fn bit(self) -> u128 {
        1_u128.wrapping_shl(self.position())
    }

    /// The queue of a mask's lowest set bit, `position` its index. A mask
    /// holds the bits of queues alone and is not empty where it is read,
    /// so its position's peer is one of the `PEERS` (the reduction below
    /// `PEERS` is the reads' own).
    fn of_bit(position: Index<POSITIONS>) -> Self {
        let position = position.get();
        Self {
            peer: Peer::of_index(Index::residue(position.wrapping_shr(TID_BITS))),
            tid: Index::<TIDS>::residue(position).read(&WmmUserPriority::ALL),
        }
    }
}

/// The port's lists are the engine's queues: a frame waits behind its peer's
/// of its TID alone.
impl<const PEERS: usize> TxQueue for QueueId<PEERS> {
    fn category(self) -> WmmAccessCategory {
        self.tid.access_category()
    }
}

impl<const PEERS: usize, const QUEUES: usize> TxQueuePlace<QUEUES> for QueueId<PEERS> {
    fn place(self) -> Index<QUEUES> {
        const {
            if QUEUES != PEERS * TIDS {
                panic!("a list a peer and TID");
            }
        };
        Index::residue(
            usize::from(self.peer.to_u8())
                .wrapping_mul(TIDS)
                .wrapping_add(self.tid_index().get()),
        )
    }
}

/// A set of peers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PeerSet<const PEERS: usize>(u32);

impl<const PEERS: usize> PeerSet<PEERS> {
    pub(crate) const EMPTY: Self = const {
        if PEERS > 32 {
            panic!("a peer has a bit of the set");
        }
        Self(0)
    };

    pub(crate) fn insert(&mut self, peer: Peer<PEERS>) {
        self.0 |= Self::bit(peer);
    }

    pub(crate) fn has(self, peer: Peer<PEERS>) -> bool {
        self.0 & Self::bit(peer) != 0
    }

    /// Below 32 by the set's making.
    fn bit(peer: Peer<PEERS>) -> u32 {
        1_u32.wrapping_shl(u32::from(peer.to_u8()))
    }
}

/// A set of queues.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueSet<const PEERS: usize>(u128);

impl<const PEERS: usize> QueueSet<PEERS> {
    pub const EMPTY: Self = Self(0);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, queue: QueueId<PEERS>) {
        self.0 |= queue.bit();
    }

    pub fn remove(&mut self, queue: QueueId<PEERS>) {
        self.0 &= !queue.bit();
    }

    /// The first of them by peer and TID.
    pub fn first(self) -> Option<QueueId<PEERS>> {
        (!self.is_empty()).then(|| QueueId::of_bit(Index::trailing_zeros(self.0)))
    }
}

impl QueueId<1> {
    /// The station's one peer's queue of `tid`.
    pub const fn of_tid(tid: WmmUserPriority) -> Self {
        Self::new(crate::engine::ACCESS_POINT, tid)
    }
}

/// The queues of `PEERS` peers over a pool of `POOL` MSDUs (below 255);
/// `PEERS` at most 16.
pub struct TxQueues<M, const POOL: usize, const PEERS: usize> {
    msdus: [Option<OutboundMsdu<M>>; POOL],
    /// Each place's successor in its list: its queue's, or the free list's.
    next: [u8; POOL],
    /// The free list of places freed, and the places never used, from
    /// `fresh` on.
    free: u8,
    fresh: u8,
    /// Per queue: its head and tail places, and the air its attempts took
    /// against the other queues of its peer and access category.
    heads: [[u8; TIDS]; PEERS],
    tails: [[u8; TIDS]; PEERS],
    served: [[u32; TIDS]; PEERS],
    /// Per peer: the air its attempts took, against the other peers.
    peer_served: [u32; PEERS],
    /// Queues that hold an MSDU, and those that wait.
    active: u128,
    blocked: u128,
    /// The dearest known attempt: what an attempt of unknown cost is
    /// charged.
    dearest: u32,
}

impl<M, const POOL: usize, const PEERS: usize> Default for TxQueues<M, POOL, PEERS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M, const POOL: usize, const PEERS: usize> TxQueues<M, POOL, PEERS> {
    /// Empty queues, built where they live (a `const` item or a placed
    /// initializer).
    pub const fn new() -> Self {
        const {
            if POOL >= END as usize {
                panic!("a pool place is a u8 below END");
            }
        };
        Self {
            msdus: [const { None }; POOL],
            next: [END; POOL],
            free: END,
            fresh: 0,
            heads: [[END; TIDS]; PEERS],
            tails: [[END; TIDS]; PEERS],
            served: [[0; TIDS]; PEERS],
            peer_served: [0; PEERS],
            active: 0,
            blocked: 0,
            dearest: 0,
        }
    }

    /// The queues' whole state, for the engine's search.
    #[cfg(test)]
    pub(crate) fn key(&self) -> std::string::String
    where
        M: core::fmt::Debug,
    {
        std::format!(
            "{:?}|{:?}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}",
            self.msdus,
            self.next,
            self.free,
            self.fresh,
            self.heads,
            self.tails,
            self.served,
            self.peer_served,
            self.active,
            self.blocked,
            self.dearest
        )
    }

    /// The MSDUs the queues hold.
    pub fn count(&self) -> usize {
        self.msdus.iter().filter(|msdu| msdu.is_some()).count()
    }

    /// Whether the pool takes another MSDU.
    pub const fn has_room(&self) -> bool {
        self.free != END || (self.fresh as usize) < POOL
    }

    /// Whether `queue` holds an MSDU and does not wait.
    pub fn ready(&self, queue: QueueId<PEERS>) -> bool {
        self.active & !self.blocked & queue.bit() != 0
    }

    /// Queue the MSDU of `memory`, `length` and `priority` behind its
    /// queue's others, written into its pool place.
    ///
    /// # Errors
    /// The memory back: the pool is full.
    pub fn push_parts(
        &mut self,
        queue: QueueId<PEERS>,
        memory: M,
        length: usize,
        priority: WmmUserPriority,
    ) -> Result<(), M> {
        self.push(
            queue,
            OutboundMsdu {
                memory,
                length,
                priority,
            },
        )
        .map_err(|msdu| msdu.memory)
    }

    /// Queue `msdu` behind its queue's others.
    ///
    /// # Errors
    /// The MSDU back: the pool is full.
    pub fn push(
        &mut self,
        queue: QueueId<PEERS>,
        msdu: OutboundMsdu<M>,
    ) -> Result<(), OutboundMsdu<M>> {
        let Some(place) = self.take_free() else {
            return Err(msdu);
        };
        self.place(place, msdu, END);
        match self.tail(queue) {
            END => {
                self.set_head(queue, place);
                self.activated(queue);
            }
            tail => self.link(tail, place),
        }
        self.set_tail(queue, place);
        Ok(())
    }

    /// Put `msdu` back at the head of its queue: the plane did not take it.
    ///
    /// # Errors
    /// The MSDU back: the pool is full, which a place just emptied rules
    /// out.
    pub fn push_front(
        &mut self,
        queue: QueueId<PEERS>,
        msdu: OutboundMsdu<M>,
    ) -> Result<(), OutboundMsdu<M>> {
        let Some(place) = self.take_free() else {
            return Err(msdu);
        };
        let head = self.head(queue);
        self.place(place, msdu, head);
        self.set_head(queue, place);
        if head == END {
            self.set_tail(queue, place);
            self.activated(queue);
        }
        Ok(())
    }

    /// The oldest MSDU of `queue`, read where it waits.
    pub fn oldest(&self, queue: QueueId<PEERS>) -> Option<&OutboundMsdu<M>> {
        self.msdus.get(usize::from(self.head(queue)))?.as_ref()
    }

    /// The oldest MSDU of `queue`.
    pub fn pop(&mut self, queue: QueueId<PEERS>) -> Option<OutboundMsdu<M>> {
        let place = self.head(queue);
        if place == END {
            return None;
        }
        let next = self.next.get(usize::from(place)).copied().unwrap_or(END);
        self.set_head(queue, next);
        if next == END {
            self.set_tail(queue, END);
            self.active &= !queue.bit();
        }
        let msdu = self
            .msdus
            .get_mut(usize::from(place))
            .and_then(Option::take);
        self.link(place, self.free);
        self.free = place;
        msdu
    }

    /// The oldest MSDU of any queue: for a stop, which returns them all.
    pub fn pop_any(&mut self) -> Option<OutboundMsdu<M>> {
        if self.active == 0 {
            return None;
        }
        self.pop(QueueId::of_bit(Index::trailing_zeros(self.active)))
    }

    /// `queue`'s head waits for its window: the queue is not ready until
    /// [`Self::unblock`].
    pub fn block(&mut self, queue: QueueId<PEERS>) {
        self.blocked |= queue.bit();
    }

    /// A settlement or an agreement may have freed a queue:
    /// every queue is ready again while it holds an MSDU.
    pub fn unblock(&mut self) {
        self.blocked = 0;
    }

    /// The queue the next transmission starts from, `hold` aside.
    pub fn select(&self, hold: Option<QueueId<PEERS>>) -> Option<QueueId<PEERS>> {
        let mut ready = self.active & !self.blocked;
        if let Some(hold) = hold {
            ready &= !hold.bit();
        }
        self.least_air(QueueSet(ready))
    }

    /// Of `among` the queue the next transmission starts from, whether it
    /// holds an MSDU here or a frame in the port: of the highest access
    /// category there the peer that had the least air, and of its queues the
    /// one that had the least.
    pub fn least_air(&self, among: QueueSet<PEERS>) -> Option<QueueId<PEERS>> {
        let QueueSet(ready) = among;
        // None, or only one: no comparison.
        if ready == 0 || ready.is_power_of_two() {
            return among.first();
        }
        // The highest category any ready queue holds.
        let rank = Peer::<PEERS>::every()
            .flat_map(|peer| {
                WmmUserPriority::ALL
                    .into_iter()
                    .map(move |tid| QueueId::new(peer, tid))
            })
            .filter(|queue| ready & queue.bit() != 0)
            .map(|queue| rank(queue.tid()))
            .max()?;
        let mut best: Option<(u32, u32, QueueId<PEERS>)> = None;
        for peer in Peer::<PEERS>::every() {
            let peer_air = peer.read(&self.peer_served);
            for tid in WmmUserPriority::ALL {
                let queue = QueueId::new(peer, tid);
                if ready & queue.bit() == 0 || self::rank(tid) != rank {
                    continue;
                }
                let air = self.air(queue);
                let better = best.is_none_or(|(best_peer, best_air, _)| {
                    peer_air < best_peer || (peer_air == best_peer && air < best_air)
                });
                if better {
                    best = Some((peer_air, air, queue));
                }
            }
        }
        best.map(|(_, _, queue)| queue)
    }

    /// One attempt of `queue` ended, costing `cost`: its queue and its peer
    /// take it once. An attempt of unknown cost takes the dearest known
    /// one, never nothing.
    pub fn charge(&mut self, queue: QueueId<PEERS>, cost: TxEstimate) {
        // The counters hold microseconds in a `u32`: an estimate past it
        // is charged as an unknown one.
        let known = match cost {
            TxEstimate::Estimated(airtime) => u32::try_from(airtime.as_micros()).ok(),
            TxEstimate::Unknown => None,
        };
        let micros = match known {
            Some(micros) => {
                self.dearest = self.dearest.max(micros);
                micros
            }
            None => self.dearest.max(1),
        };
        let served = queue.slot(&mut self.served);
        *served = served.saturating_add(micros);
        let served = queue.peer().slot(&mut self.peer_served);
        *served = served.saturating_add(micros);
        // Accounts are compared with each other only: once one nears its
        // end, every account of its kind halves, which keeps their order
        // (a < b gives a / 2 <= b / 2) in every category, so none saturates.
        if self.peer_served.iter().any(|served| *served > u32::MAX / 2) {
            for served in &mut self.peer_served {
                *served >>= 1;
            }
        }
        let tids = queue.peer().slot(&mut self.served);
        if tids.iter().any(|served| *served > u32::MAX / 2) {
            for served in tids {
                *served >>= 1;
            }
        }
    }

    /// Whether any of `peer`'s queues holds an MSDU.
    pub fn holds(&self, peer: Peer<PEERS>) -> bool {
        self.active & Self::peer_mask(peer) != 0
    }

    /// The oldest MSDU of any of `peer`'s queues: for an association that
    /// ended, whose MSDUs go back one by one.
    pub fn pop_peer(&mut self, peer: Peer<PEERS>) -> Option<OutboundMsdu<M>> {
        let mine = self.active & Self::peer_mask(peer);
        if mine == 0 {
            return None;
        }
        self.pop(QueueId::of_bit(Index::trailing_zeros(mine)))
    }

    /// Start `peer`'s accounts anew and clear its waits, its queues empty:
    /// no later association of its place is charged for an earlier one's
    /// air or waits on its window.
    pub fn reset_peer(&mut self, peer: Peer<PEERS>) {
        self.blocked &= !Self::peer_mask(peer);
        *peer.slot(&mut self.served) = [0; TIDS];
        *peer.slot(&mut self.peer_served) = 0;
    }

    /// Hand every queued MSDU to `returned`, every queue emptied.
    pub fn drain(&mut self, mut returned: impl FnMut(OutboundMsdu<M>)) {
        while let Some(msdu) = self.pop_any() {
            returned(msdu);
        }
        self.blocked = 0;
    }

    /// The bits of `peer`'s queues: its first queue's eight.
    fn peer_mask(peer: Peer<PEERS>) -> u128 {
        0xff_u128.wrapping_shl(QueueId::new(peer, WmmUserPriority::UP0).position())
    }

    pub fn air(&self, queue: QueueId<PEERS>) -> u32 {
        queue.read(&self.served)
    }

    fn take_free(&mut self) -> Option<u8> {
        let place = self.free;
        if place == END {
            // A place never used, while the pool has one.
            if usize::from(self.fresh) >= POOL {
                return None;
            }
            let fresh = self.fresh;
            self.fresh = fresh.saturating_add(1);
            return Some(fresh);
        }
        self.free = self.next.get(usize::from(place)).copied().unwrap_or(END);
        Some(place)
    }

    fn place(&mut self, place: u8, msdu: OutboundMsdu<M>, next: u8) {
        if let Some(slot) = self.msdus.get_mut(usize::from(place)) {
            *slot = Some(msdu);
        }
        self.link(place, next);
    }

    fn link(&mut self, place: u8, next: u8) {
        if let Some(link) = self.next.get_mut(usize::from(place)) {
            *link = next;
        }
    }

    fn head(&self, queue: QueueId<PEERS>) -> u8 {
        queue.read(&self.heads)
    }

    fn tail(&self, queue: QueueId<PEERS>) -> u8 {
        queue.read(&self.tails)
    }

    fn set_head(&mut self, queue: QueueId<PEERS>, place: u8) {
        *queue.slot(&mut self.heads) = place;
    }

    fn set_tail(&mut self, queue: QueueId<PEERS>, place: u8) {
        *queue.slot(&mut self.tails) = place;
    }

    /// `queue` starts to hold MSDUs: neither it nor its peer takes credit
    /// for air it did not ask for while idle. Each starts level with the
    /// least served of its kind that holds MSDUs.
    fn activated(&mut self, queue: QueueId<PEERS>) {
        let peer = queue.peer();
        let peer_was_idle = self.active & Self::peer_mask(peer) == 0;
        self.active |= queue.bit();
        let category = rank(queue.tid());
        let least_queue = WmmUserPriority::ALL
            .into_iter()
            .filter(|tid| *tid != queue.tid() && rank(*tid) == category)
            .map(|tid| QueueId::new(peer, tid))
            .filter(|other| self.active & other.bit() != 0)
            .map(|other| self.air(other))
            .min();
        if let Some(least) = least_queue {
            let served = queue.slot(&mut self.served);
            *served = (*served).max(least);
        }
        if peer_was_idle {
            let least_peer = Peer::<PEERS>::every()
                .filter(|other| *other != peer)
                .filter(|other| self.active & Self::peer_mask(*other) != 0)
                .map(|other| other.read(&self.peer_served))
                .min();
            if let Some(least) = least_peer {
                let served = peer.slot(&mut self.peer_served);
                *served = (*served).max(least);
            }
        }
    }
}

/// An access category's precedence: voice first, then video, best effort,
/// background.
pub(crate) const fn rank(tid: WmmUserPriority) -> u8 {
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    match tid.access_category() {
        Ac::Voice => 3,
        Ac::Video => 2,
        Ac::BestEffort => 1,
        Ac::Background => 0,
    }
}

#[cfg(test)]
mod tests;
