//! The MAC's transmit queues: one logical queue per radio peer and TID. What waits
//! lies in the network's storage, and is a bit here a peer and the user priority the
//! network asked for; what is laid lies in the port's lists.
//!
//! The MAC chooses the queue the next buffer is lent for, and the one the next
//! transmission starts from: the highest
//! access category any queue that may go holds; of the peers with such a queue of
//! it, the one that had the least air; and of that peer's queues of it, the
//! one that had the least air. Several TIDs of one peer earn it no more air
//! than one. Each attempt that ended is charged once, whole, to
//! its queue and its peer. A transmission of one queue is the quantum.

use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{TxEstimate, TxQueue, TxQueuePlace};
use oer_protocols_ieee80211_wire::qos::{WmmAccessCategory, WmmUserPriority};

use crate::engine::Peer;
use crate::network::Priorities;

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

    /// Whether `queue` is of the set.
    pub fn has(self, queue: QueueId<PEERS>) -> bool {
        self.0 & queue.bit() != 0
    }

    /// Whether any queue of `peer` is of the set.
    pub fn of(self, peer: Peer<PEERS>) -> bool {
        WmmUserPriority::ALL
            .into_iter()
            .any(|tid| self.has(QueueId::new(peer, tid)))
    }

    /// Its queues.
    pub fn each(mut self) -> impl Iterator<Item = QueueId<PEERS>> {
        core::iter::from_fn(move || {
            let first = self.first()?;
            self.remove(first);
            Some(first)
        })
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

/// What waits for the engine's queues, and the air each took.
pub struct TxQueues<const PEERS: usize> {
    /// Where something may wait in the network's storage: a peer and the user priority
    /// asked for. Set by a raise and by an answer that says more waits; cleared by a
    /// grant and by the link's end.
    waits: QueueSet<PEERS>,
    /// Per queue: the air its attempts
    /// took against the other queues of its peer and access category.
    served: [[u32; TIDS]; PEERS],
    /// Per peer: the air its attempts took, against the other peers.
    peer_served: [u32; PEERS],
    /// The dearest known attempt: what an attempt of unknown cost is
    /// charged.
    dearest: u32,
}

impl<const PEERS: usize> Default for TxQueues<PEERS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const PEERS: usize> TxQueues<PEERS> {
    /// Nothing waits, and no air was taken.
    pub const fn new() -> Self {
        Self {
            waits: QueueSet::EMPTY,
            served: [[0; TIDS]; PEERS],
            peer_served: [0; PEERS],
            dearest: 0,
        }
    }

    /// The queues' whole state, for the engine's search.
    #[cfg(test)]
    pub(crate) fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{:?}|{}",
            self.waits,
            self.served,
            self.peer_served,
            self.dearest
        )
    }

    /// Where something may wait: a peer and the user priority asked for.
    pub const fn waits(&self) -> QueueSet<PEERS> {
        self.waits
    }

    /// Something waits for `peer`, of `priority` as it was asked for.
    pub fn wait(&mut self, peer: Peer<PEERS>, priority: WmmUserPriority) {
        self.waits.insert(QueueId::new(peer, priority));
    }

    /// A buffer is granted for `peer` and `priorities`: what waits of them is taken.
    pub fn granted(&mut self, peer: Peer<PEERS>, priorities: Priorities) {
        for priority in priorities.each() {
            self.waits.remove(QueueId::new(peer, priority));
        }
    }

    /// Of `among` the queue the next buffer is lent for or the next
    /// transmission starts from: of the highest access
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

    /// `peer`'s link ended, or its next begins: nothing waits for it, and its accounts
    /// start anew, so that no later association of its place is charged for an earlier
    /// one's air.
    pub fn reset_peer(&mut self, peer: Peer<PEERS>) {
        for tid in WmmUserPriority::ALL {
            self.waits.remove(QueueId::new(peer, tid));
        }
        *peer.slot(&mut self.served) = [0; TIDS];
        *peer.slot(&mut self.peer_served) = 0;
    }

    pub fn air(&self, queue: QueueId<PEERS>) -> u32 {
        queue.read(&self.served)
    }

    /// `queue` begins to hold work, beside `busy`, those that hold some: neither it nor
    /// its peer takes credit
    /// for air it did not ask for while idle. Each starts level with the
    /// least served of its kind that holds work.
    ///
    /// A queue holds work while something waits for it, or the port holds a buffer lent
    /// or a frame laid for it. The bits alone do not say it: a busy queue's falls at each
    /// grant and rises with each frame that says more waits.
    pub fn begins(&mut self, queue: QueueId<PEERS>, busy: QueueSet<PEERS>) {
        let peer = queue.peer();
        let category = rank(queue.tid());
        let least_queue = WmmUserPriority::ALL
            .into_iter()
            .filter(|tid| *tid != queue.tid() && rank(*tid) == category)
            .map(|tid| QueueId::new(peer, tid))
            .filter(|other| busy.has(*other))
            .map(|other| self.air(other))
            .min();
        if let Some(least) = least_queue {
            let served = queue.slot(&mut self.served);
            *served = (*served).max(least);
        }
        if !busy.of(peer) {
            let least_peer = Peer::<PEERS>::every()
                .filter(|other| busy.of(*other))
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
