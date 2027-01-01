//! The MAC's transmit queues: one logical queue per radio peer and TID. What waits
//! lies in the network's storage, and is a bit here a peer and the user priority the
//! network asked for; what is laid lies in the port's lists.
//!
//! The MAC chooses the queue the next buffer is lent for, and the one the next
//! transmission starts from: the highest
//! access category any queue that may go holds; of the peers with such a queue of
//! it, the one that had the least air; and of that peer's queues of it, the
//! one that had the least air. Several TIDs of one peer and category earn it no more air
//! than one. Each attempt that ended is charged once, whole, to
//! its queue and its peer. A transmission of one queue is the quantum.

use oer_portable_time_values::Duration;
use oer_portable_values_bounded::{Index, bits::U8};
use oer_protocols_ieee80211_contracts_lower_mac::{
    TxContender, TxEstimate, TxQueue, TxQueuePlace, TxQueueSet, VifRole,
};
use oer_protocols_ieee80211_wire::qos::{Priorities, WmmAccessCategory, WmmUserPriority};

use crate::engine::Peer;
use crate::own::GIVEN_FRAMES;
use oer_protocols_ieee80211_core_upper_mac::peers::PeerSet;

/// TIDs, hence queues, of one peer.
const TIDS: usize = 8;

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

    /// Its list in the port.
    pub const fn list(self) -> TxList<PEERS> {
        TxList::Data(self)
    }

    /// Its access category, whose hardware queue its chains go from.
    pub(crate) fn category(self) -> WmmAccessCategory {
        self.tid.access_category()
    }

    /// `peer`'s queues of `category`.
    pub fn of_category(
        peer: Peer<PEERS>,
        category: WmmAccessCategory,
    ) -> impl Iterator<Item = Self> {
        Priorities::of(category)
            .each()
            .map(move |tid| Self { peer, tid })
    }

    /// The TID as an index of a peer's queues.
    fn tid_index(self) -> Index<TIDS> {
        Index::residue(usize::from(self.tid.value()))
    }

    /// `table`'s entry of this queue.
    fn read<T: Copy>(self, table: &[[T; TIDS]; PEERS]) -> T {
        self.tid_index().read(self.peer.entry(table))
    }

    fn slot<T>(self, table: &mut [[T; TIDS]; PEERS]) -> &mut T {
        self.tid_index().slot(self.peer.slot(table))
    }
}

/// A list of the port: what waits in one line for the air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxList<const PEERS: usize> {
    /// The data of a peer's TID, which waits behind that of its queue alone.
    Data(QueueId<PEERS>),
    /// What the engine writes itself, and what the interface's controller gives, in the name of the
    /// interface of this role, whoever it is for.
    Own(VifRole, OwnList),
}

impl<const PEERS: usize> TxList<PEERS> {
    /// The queue, when the list is a peer's data.
    pub const fn data(self) -> Option<QueueId<PEERS>> {
        match self {
            Self::Data(queue) => Some(queue),
            Self::Own(..) => None,
        }
    }
}

/// A list of an interface's own. A list goes from its head alone, so what may lie while another goes
/// has a list of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnList {
    /// What goes where the interface is, that this contender sends.
    Home(TxContender),
    /// The controller's frame of this line, when it is for a channel that its order names
    /// ([`FrameGoes::On`](crate::engine::FrameGoes::On)): one at a time. What waits for home, or for
    /// a third channel, keeps none back that is where it goes.
    Elsewhere(Index<GIVEN_FRAMES>),
}

impl OwnList {
    /// The lists of an interface.
    const COUNT: usize = CONTENDERS.len() + GIVEN_FRAMES;

    /// Every list of an interface, in the order of their contenders, a beacon's first.
    pub(crate) fn every() -> impl Iterator<Item = Self> {
        CONTENDERS.into_iter().flat_map(|contender| {
            let elsewhere = Index::every()
                .map(Self::Elsewhere)
                .filter(move |list| list.contender() == contender);
            core::iter::once(Self::Home(contender)).chain(elsewhere)
        })
    }

    /// Whose contention its frames are sent by. A controller's frame that lies in an interface's own
    /// list is a management frame.
    pub(crate) const fn contender(self) -> TxContender {
        match self {
            Self::Home(contender) => contender,
            Self::Elsewhere(_) => MANAGEMENT,
        }
    }

    /// Its place among an interface's.
    fn place(self) -> usize {
        match self {
            Self::Home(TxContender::Category(category)) => {
                *category.select(const { &[0, 1, 2, 3] })
            }
            Self::Home(TxContender::Beacon) => WmmAccessCategory::ALL.len(),
            Self::Elsewhere(at) => CONTENDERS.len().wrapping_add(at.get()),
        }
    }
}

/// The contender of a management frame.
pub(crate) const MANAGEMENT: TxContender = TxContender::Category(WmmAccessCategory::Voice);

/// The contenders of an interface's own lists, a beacon first.
pub(crate) const CONTENDERS: [TxContender; 5] = [
    TxContender::Beacon,
    TxContender::Category(WmmAccessCategory::Voice),
    TxContender::Category(WmmAccessCategory::Video),
    TxContender::Category(WmmAccessCategory::BestEffort),
    TxContender::Category(WmmAccessCategory::Background),
];

impl<const PEERS: usize> TxList<PEERS> {
    /// The lists of `PEERS` peers: a TID's each, and each interface's own behind them.
    pub const COUNT: usize = QueueId::<PEERS>::COUNT + 2 * OwnList::COUNT;

    /// The engine's own of the interface of `role`.
    pub(crate) fn own(role: VifRole) -> impl Iterator<Item = Self> {
        OwnList::every().map(move |list| Self::Own(role, list))
    }
}

/// The lists of a port that hold something: the TIDs of each peer, and those of each interface's own.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TxHeld<const PEERS: usize> {
    /// Those of the peers' data.
    pub data: QueueSet<PEERS>,
    station: OwnLists,
    access_point: OwnLists,
}

impl<const PEERS: usize> TxHeld<PEERS> {
    /// The own lists of the interface of `role`.
    pub(crate) const fn own(&self, role: VifRole) -> OwnLists {
        match role {
            VifRole::Station => self.station,
            VifRole::AccessPoint => self.access_point,
        }
    }

    const fn own_mut(&mut self, role: VifRole) -> &mut OwnLists {
        match role {
            VifRole::Station => &mut self.station,
            VifRole::AccessPoint => &mut self.access_point,
        }
    }
}

impl<const PEERS: usize> TxQueueSet<TxList<PEERS>> for TxHeld<PEERS> {
    const EMPTY: Self = Self {
        data: QueueSet::EMPTY,
        station: OwnLists::EMPTY,
        access_point: OwnLists::EMPTY,
    };

    fn insert(&mut self, list: TxList<PEERS>) {
        match list {
            TxList::Data(queue) => self.data.insert(queue),
            TxList::Own(role, list) => {
                let own = self.own_mut(role);
                own.0 |= OwnLists::bit(list);
            }
        }
    }

    fn remove(&mut self, list: TxList<PEERS>) {
        match list {
            TxList::Data(queue) => self.data.remove(queue),
            TxList::Own(role, list) => {
                let own = self.own_mut(role);
                own.0 &= !OwnLists::bit(list);
            }
        }
    }
}

/// A set of an interface's own lists: a bit for the place of each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OwnLists(u32);

impl OwnLists {
    const EMPTY: Self = Self(0);

    fn bit(list: OwnList) -> u32 {
        1_u32.wrapping_shl(u32::try_from(list.place()).unwrap_or(0))
    }

    pub(crate) fn has(self, list: OwnList) -> bool {
        self.0 & Self::bit(list) != 0
    }

    pub(crate) const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

const _: () = {
    if OwnList::COUNT > u32::BITS as usize {
        panic!("a bit for each own list of an interface");
    }
};

impl<const PEERS: usize> From<QueueId<PEERS>> for TxList<PEERS> {
    fn from(queue: QueueId<PEERS>) -> Self {
        queue.list()
    }
}

impl<const PEERS: usize> TxQueue for TxList<PEERS> {
    type Set = TxHeld<PEERS>;
    type Lent = QueueId<PEERS>;

    fn contender(self) -> TxContender {
        match self {
            Self::Data(queue) => TxContender::Category(queue.tid.access_category()),
            Self::Own(_, list) => list.contender(),
        }
    }
}

impl<const PEERS: usize, const LISTS: usize> TxQueuePlace<LISTS> for TxList<PEERS> {
    fn place(self) -> Index<LISTS> {
        const {
            if LISTS != Self::COUNT {
                panic!("a list a peer and TID, and each interface's own");
            }
        };
        let behind = QueueId::<PEERS>::COUNT;
        Index::residue(match self {
            Self::Data(queue) => usize::from(queue.peer.to_u8())
                .wrapping_mul(TIDS)
                .wrapping_add(queue.tid_index().get()),
            Self::Own(role, list) => {
                let interface = match role {
                    VifRole::Station => 0,
                    VifRole::AccessPoint => OwnList::COUNT,
                };
                behind.wrapping_add(interface).wrapping_add(list.place())
            }
        })
    }
}

/// A set of queues: the TIDs of each peer, an octet a peer that the radio may have. So a station's, which has
/// one, is an octet.
///
/// **A walk goes four peers at a word**, and in a word by the bits that are set: of a radio with sixteen peers it looks
/// four times, whoever has something. The order is the peers', and a peer's TIDs'. The last word has the peers that are
/// left, the one of a station among them.
#[derive(Clone, Debug, Eq, PartialEq)]
#[repr(align(4))]
pub struct QueueSet<const PEERS: usize>([Priorities; PEERS]);

/// Each of four peers' TIDs, the first one's in the lowest octet.
type Four = u32;

/// The same TIDs of each of four.
const fn of_four(tids: Priorities) -> Four {
    0x0101_0101_u32.wrapping_mul(tids.bits() as Four)
}

/// The word of four peers: one load, for the set lies at a word's bounds.
const fn word([one, two, three, four]: [Priorities; 4]) -> Four {
    one.bits() as Four
        | (two.bits() as Four) << 8
        | (three.bits() as Four) << 16
        | (four.bits() as Four) << 24
}

/// Which of the four of `word` have any, a bit each, the first one's the lowest.
const fn any_of_four(word: Four) -> u32 {
    /// Each octet but for its highest bit.
    const LOWER: Four = 0x7f7f_7f7f;
    /// Brings the lowest bits of the four octets together in the highest octet, each to its place there: no other sum of
    /// them comes into that half of an octet.
    const TOGETHER: Four = 1 << 24 | 1 << 17 | 1 << 10 | 1 << 3;
    // The sum carries into the highest bit of an octet that has any below it, and never out of it.
    let any = ((word & LOWER).wrapping_add(LOWER) | word) & !LOWER;
    (any >> 7).wrapping_mul(TOGETHER) >> 24 & 0xf
}

impl<const PEERS: usize> QueueSet<PEERS> {
    pub const EMPTY: Self = Self([Priorities::EMPTY; PEERS]);

    /// Every queue of every peer.
    pub const ALL: Self = Self([Priorities::ALL; PEERS]);

    /// How many words it has: one for each four peers, and one for those that are left.
    const WORDS: usize = PEERS.wrapping_add(3) / 4;

    /// The word of the four peers from `4 * at` on, or of the three or fewer that are left.
    fn word(&self, at: usize) -> Four {
        let rest = self.0.get(at.wrapping_mul(4)..).unwrap_or(&[]);
        match rest.first_chunk::<4>() {
            Some(four) => word(*four),
            None => {
                let last_first = rest.iter().rev();
                last_first.fold(0, |word, tids| word << 8 | Four::from(tids.bits()))
            }
        }
    }

    /// Its words.
    fn words(&self) -> impl Iterator<Item = Four> {
        (0..Self::WORDS).map(|at| self.word(at))
    }

    /// Those that both have.
    fn words_of_both(&self, other: &Self) -> impl Iterator<Item = Four> {
        (0..Self::WORDS).map(|at| self.word(at) & other.word(at))
    }

    pub fn insert(&mut self, queue: QueueId<PEERS>) {
        let tids = queue.peer.index().slot(&mut self.0);
        *tids = tids.with(queue.tid);
    }

    /// Every queue of each of `peers`.
    pub(crate) fn of_peers(peers: PeerSet<PEERS>) -> Self {
        let mut all = Self::EMPTY;
        for peer in peers.each() {
            all.insert_all(Peer::of_index(peer));
        }
        all
    }

    /// Every queue of `peer`.
    pub(crate) fn insert_all(&mut self, peer: Peer<PEERS>) {
        *peer.index().slot(&mut self.0) = Priorities::ALL;
    }

    pub fn remove(&mut self, queue: QueueId<PEERS>) {
        let tids = queue.peer.index().slot(&mut self.0);
        *tids = tids.without(queue.tid);
    }

    /// The set without the queues of `other`.
    #[must_use]
    pub(crate) fn less(mut self, other: &Self) -> Self {
        for (tids, others) in self.0.iter_mut().zip(&other.0) {
            *tids = tids.less(*others);
        }
        self
    }

    /// Of the queues of `category` those of `stay` alone are left, where they were there.
    pub(crate) fn leave_of<const STAY: usize>(
        &mut self,
        category: WmmAccessCategory,
        stay: [Option<QueueId<PEERS>>; STAY],
    ) {
        let stay = stay.map(|queue| queue.filter(|queue| self.has(*queue)));
        let named = Priorities::of(category);
        for tids in &mut self.0 {
            *tids = tids.less(named);
        }
        for queue in stay.into_iter().flatten() {
            self.insert(queue);
        }
    }

    /// Every queue of `peer` leaves.
    pub(crate) fn remove_all(&mut self, peer: Peer<PEERS>) {
        *peer.index().slot(&mut self.0) = Priorities::EMPTY;
    }

    /// Whether `queue` is of the set.
    pub fn has(&self, queue: QueueId<PEERS>) -> bool {
        self.of_peer(queue.peer).has(queue.tid)
    }

    /// Whether any queue of `peer` is of the set.
    pub fn of(&self, peer: Peer<PEERS>) -> bool {
        !self.of_peer(peer).is_empty()
    }

    /// Whether it has none.
    pub fn is_empty(&self) -> bool {
        self.words().all(|word| word == 0)
    }

    /// The TIDs whose queue of `peer` is of the set.
    fn of_peer(&self, peer: Peer<PEERS>) -> Priorities {
        *peer.index().entry(&self.0)
    }

    /// The TIDs of which any peer has a queue in the set.
    fn of_any(&self) -> Priorities {
        let any = self.words().fold(0, core::ops::BitOr::bitor);
        let any = any | any >> 16;
        Priorities::from_bits(U8::<8>::field_u32::<0>(any | any >> 8).get())
    }

    /// Of each category the peers with any queue of it in the set.
    fn by_category(&self) -> [PeerSet<PEERS>; 4] {
        let mut peers = [PeerSet::EMPTY; 4];
        // The first peer of the word.
        let mut at = 0_u32;
        for word in self.words() {
            if word != 0 {
                for category in WmmAccessCategory::ALL {
                    let of_it = any_of_four(word & of_four(Priorities::of(category)));
                    let peers = category.select_mut(&mut peers);
                    *peers = peers.or(PeerSet::from_bits(of_it.wrapping_shl(at)));
                }
            }
            at = at.wrapping_add(4);
        }
        peers
    }

    /// Whether one of a higher category than `category` is there.
    pub(crate) fn has_higher(&self, category: WmmAccessCategory) -> bool {
        let higher = CATEGORIES
            .into_iter()
            .take_while(|other| *other != category)
            .map(Priorities::of)
            .fold(Priorities::EMPTY, Priorities::either);
        !self.of_any().both(higher).is_empty()
    }

    /// Its queues of `category`, by peer and TID.
    pub(crate) fn each_of(
        &self,
        category: WmmAccessCategory,
    ) -> impl Iterator<Item = QueueId<PEERS>> {
        let named = of_four(Priorities::of(category));
        by_peer(self.words().map(move |word| word & named))
    }

    /// The queues of `category` that both have, by peer and TID. None of the other categories is worked
    /// out.
    pub(crate) fn each_of_both(
        &self,
        other: &Self,
        category: WmmAccessCategory,
    ) -> impl Iterator<Item = QueueId<PEERS>> {
        let named = of_four(Priorities::of(category));
        by_peer(self.words_of_both(other).map(move |word| word & named))
    }

    /// Its queues, by peer and TID.
    pub fn each(&self) -> impl Iterator<Item = QueueId<PEERS>> {
        by_peer(self.words())
    }

    /// The queues that both have, by peer and TID.
    pub(crate) fn each_both(&self, other: &Self) -> impl Iterator<Item = QueueId<PEERS>> {
        by_peer(self.words_of_both(other))
    }

    /// The first of them by peer and TID.
    pub fn first(&self) -> Option<QueueId<PEERS>> {
        self.each().next()
    }
}

/// The queues of `words`, which are each four peers' in their order: a step a queue, and one a word.
fn by_peer<const PEERS: usize>(
    mut words: impl Iterator<Item = Four>,
) -> impl Iterator<Item = QueueId<PEERS>> {
    // What is left of a word, its first peer and that of the word behind it.
    let (mut left, mut first, mut behind) = (0_u32, 0_usize, 0_usize);
    core::iter::from_fn(move || {
        while left == 0 {
            left = words.next()?;
            first = behind;
            behind = behind.wrapping_add(4);
        }
        // Below 32: three bits are the TID, and two above them which of the four.
        let at = left.trailing_zeros();
        left &= left.wrapping_sub(1);
        let tid = WmmUserPriority::new(U8::<3>::field_u32::<0>(at).get())?;
        let of_four = U8::<2>::field_u32::<3>(at).get();
        // A bit is of a peer that the set has an octet of.
        let peer = Index::residue(first.wrapping_add(usize::from(of_four)));
        Some(QueueId::new(Peer::of_index(peer), tid))
    })
}

impl QueueId<1> {
    /// The station's one peer's queue of `tid`.
    pub const fn of_tid(tid: WmmUserPriority) -> Self {
        Self::new(crate::engine::ACCESS_POINT, tid)
    }
}

/// What waits for the engine's queues, and the air each took.
///
/// **The accounts of an access category are compared among the queues that ask in it**: those
/// that may go and have something still to go. Whoever comes among them, by its work, a
/// release or a new link, begins level with the least served of those that stayed; when
/// nobody stayed, every account begins anew. So nobody is owed the air that others took while
/// it was away, and a wait has a bound. An account is a difference: the least of those that
/// stayed is nought, and what a queue that is away owes falls as the others go on.
/// The clients that wait behind the group's window ask for nothing, so a DTIM beacon may be the
/// moment when nobody stayed: a debt of a few chains at most is forgiven then.
///
/// Each category has its own accounts and its own set, as each contends for the air by
/// itself: one account of a peer over all of them would grow apart from another's without a
/// bound, a peer's that speaks from one that loads, and a newcomer level with the first would
/// silence the second.
pub struct TxQueues<const PEERS: usize> {
    /// Where something may wait in the network's storage: a peer and the user priority
    /// asked for. Set by a raise and by an answer that says more waits; cleared by a
    /// grant and by the link's end.
    waits: QueueSet<PEERS>,
    /// Per queue: how many frames wait at the network that no buffer is out for, by its last answer.
    /// Of nought its mark in `waits` stands for one.
    known: [[u8; TIDS]; PEERS],
    /// Who asked for a turn as the accounts were last levelled. [`Self::level`] alone writes
    /// it.
    asked: QueueSet<PEERS>,
    /// Per queue: the air its attempts
    /// took against the other queues of its peer and access category.
    served: [[AirTime; TIDS]; PEERS],
    /// Per peer: the air its attempts took in each category, against the other peers.
    ///
    /// The account is its place's: a new link in the place of one that left begins with what
    /// is left of that one's debt. It is paid once, and is never more than a queue may owe
    /// at all, a few chains. An account that began anew with each link would pay whoever
    /// comes again and again.
    peer_served: [[AirTime; 4]; PEERS],
    /// The queues whose own account is above nought, and of each category the peers whose account of
    /// it is: [`Self::level`] goes over them alone.
    owing: QueueSet<PEERS>,
    peers_owing: [PeerSet<PEERS>; 4],
    /// The dearest known attempt: what an attempt of unknown cost is
    /// charged.
    dearest: AirTime,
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
            known: [[0; TIDS]; PEERS],
            asked: QueueSet::EMPTY,
            served: [[AirTime::NONE; TIDS]; PEERS],
            peer_served: [[AirTime::NONE; 4]; PEERS],
            owing: QueueSet::EMPTY,
            peers_owing: [PeerSet::EMPTY; 4],
            dearest: AirTime::NONE,
        }
    }

    /// The queues' whole state, for the engine's search.
    #[cfg(test)]
    pub(crate) fn key(&self) -> std::string::String {
        std::format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            self.waits,
            self.known,
            self.asked,
            self.served,
            self.peer_served,
            self.dearest
        )
    }

    /// Where something may wait: a peer and the user priority asked for.
    pub const fn waits(&self) -> &QueueSet<PEERS> {
        &self.waits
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

    /// The network said that `frames` wait for `queue`, for which no buffer is out.
    pub fn told(&mut self, queue: QueueId<PEERS>, frames: u8) {
        *queue
            .tid()
            .select_mut(queue.peer().index().slot(&mut self.known)) = frames;
    }

    /// A buffer is lent for a frame of `queue`, which was asked for by `priorities`: how many more are
    /// known to wait. With none left the marks are taken.
    pub fn takes(&mut self, queue: QueueId<PEERS>, priorities: Priorities) -> u8 {
        let known = queue
            .tid()
            .select_mut(queue.peer().index().slot(&mut self.known));
        *known = known.saturating_sub(1);
        let left = *known;
        if left == 0 {
            self.granted(queue.peer(), priorities);
        }
        left
    }

    /// `peer`'s link ended: nothing waits for it. Its accounts stay its place's.
    pub fn left(&mut self, peer: Peer<PEERS>) {
        self.waits.remove_all(peer);
        *peer.index().slot(&mut self.known) = [0; TIDS];
    }

    /// Level the accounts: `asking` are the queues that may go and have something still to
    /// go, now. A queue whose last frame is on the air asks for nothing.
    ///
    /// Longest run: the peers that owe and those that ask, whatever places there are.
    pub fn level(&mut self, asking: &QueueSet<PEERS>) {
        // Nobody's account is above nought: only who asked is remembered, for the next time.
        if self.peers_owing.iter().all(|owing| owing.is_empty()) && self.owing.is_empty() {
            self.asked.clone_from(asking);
            return;
        }
        let (asked, asks) = (self.asked.by_category(), asking.by_category());
        let owing_now = self.owing.by_category();
        for category in WmmAccessCategory::ALL {
            let stayed = category.select(&asked).and(*category.select(&asks));
            let least = stayed
                .each()
                .map(|peer| *category.select(peer.entry(&self.peer_served)))
                .min();
            let owing = category.select_mut(&mut self.peers_owing);
            for peer in owing.each() {
                let account = category.select_mut(peer.slot(&mut self.peer_served));
                if since(account, least) == Owes::Nothing {
                    owing.remove(peer);
                }
            }
            for peer in category.select(&owing_now).each() {
                let queues = || QueueId::of_category(Peer::of_index(peer), category);
                let least = queues()
                    .filter(|queue| self.asked.has(*queue) && asking.has(*queue))
                    .map(|queue| self.air(queue))
                    .min();
                for queue in queues() {
                    if since(queue.slot(&mut self.served), least) == Owes::Nothing {
                        self.owing.remove(queue);
                    }
                }
            }
        }
        self.asked.clone_from(asking);
    }

    /// The air `queue` took: its peer's in its category, then its own among its peer's. Who
    /// took less goes first.
    fn taken(&self, queue: QueueId<PEERS>) -> (AirTime, AirTime) {
        let peer = queue.peer().read(&self.peer_served);
        (*queue.category().select(&peer), self.air(queue))
    }

    /// Whether `queue` had less air than `other`, of the same category.
    pub fn had_less(&self, queue: QueueId<PEERS>, other: QueueId<PEERS>) -> bool {
        self.taken(queue) < self.taken(other)
    }

    /// Of `among` the queue the next buffer is lent for or the next
    /// transmission starts from: of the highest access
    /// category there the peer that had the least air, and of its queues the
    /// one that had the least.
    pub fn least_air(&self, among: &QueueSet<PEERS>) -> Option<QueueId<PEERS>> {
        // The highest category any ready queue holds.
        let any = among.of_any();
        if any.is_empty() {
            return None;
        }
        let highest = CATEGORIES
            .into_iter()
            .find(|category| !any.both(Priorities::of(*category)).is_empty())?;
        among
            .each_of(highest)
            .min_by_key(|queue| self.taken(*queue))
    }

    /// The same, where a chain of `out` is on the air that no account has yet and that costs `cost`, or
    /// as much as the dearest where that is not known.
    pub fn least_air_behind(
        &self,
        among: &QueueSet<PEERS>,
        (out, cost): (QueueId<PEERS>, Option<AirTime>),
    ) -> Option<QueueId<PEERS>> {
        let cost = cost.unwrap_or_else(|| self.dearest.max(AirTime::LEAST));
        among.each_of(out.category()).min_by_key(|queue| {
            let (mut peer, mut own) = self.taken(*queue);
            if queue.peer() == out.peer() {
                peer.add(cost);
            }
            if *queue == out {
                own.add(cost);
            }
            (peer, own)
        })
    }

    /// One attempt of `queue` ended, costing `cost`: its queue and its peer
    /// take it once. An attempt of unknown cost takes the dearest known
    /// one, never nothing.
    pub fn charge(&mut self, queue: QueueId<PEERS>, cost: TxEstimate) {
        let known = match cost {
            TxEstimate::Estimated(airtime) => AirTime::of(airtime),
            TxEstimate::Unknown => None,
        };
        let took = match known {
            Some(took) => {
                self.dearest = self.dearest.max(took);
                took
            }
            None => self.dearest.max(AirTime::LEAST),
        };
        queue.slot(&mut self.served).add(took);
        let peer = queue.peer().slot(&mut self.peer_served);
        queue.category().select_mut(peer).add(took);
        if took != AirTime::NONE {
            self.owing.insert(queue);
            let owing = queue.category().select_mut(&mut self.peers_owing);
            owing.insert(queue.peer().index());
        }
    }

    pub fn air(&self, queue: QueueId<PEERS>) -> AirTime {
        queue.read(&self.served)
    }
}

/// `account` counts from `least`, what the least served of those that stayed had, and what is
/// below that is level with it; anew when nobody stayed. What it owes then.
fn since(account: &mut AirTime, least: Option<AirTime>) -> Owes {
    *account = least.map_or(AirTime::NONE, |least| account.above(least));
    match *account {
        AirTime::NONE => Owes::Nothing,
        AirTime(_) => Owes::Air,
    }
}

/// The air that attempts took, in microseconds: an account of a few attempts, which comes near no end
/// of its 32 bits and stays there if it should.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct AirTime(u32);

impl AirTime {
    const NONE: Self = Self(0);
    /// What an attempt takes at the least.
    const LEAST: Self = Self(1);

    /// What an attempt of `airtime` took; `None` past the account's bits, which says nothing of it.
    pub(crate) fn of(airtime: Duration) -> Option<Self> {
        u32::try_from(airtime.as_micros()).ok().map(Self)
    }

    /// The same as a time.
    pub(crate) const fn span(self) -> Duration {
        Duration::from_micros(self.0 as u64)
    }

    const fn add(&mut self, took: Self) {
        self.0 = self.0.saturating_add(took.0);
    }

    /// What of it is above `least`.
    const fn above(self, least: Self) -> Self {
        Self(self.0.saturating_sub(least.0))
    }
}

/// Whether an account is above nought.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Owes {
    Nothing,
    Air,
}

/// The access categories by their precedence, the highest first ([`rank`]).
const CATEGORIES: [WmmAccessCategory; 4] = [
    WmmAccessCategory::Voice,
    WmmAccessCategory::Video,
    WmmAccessCategory::BestEffort,
    WmmAccessCategory::Background,
];

/// The access categories by precedence, the last first of all.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Precedence {
    Background,
    BestEffort,
    Video,
    Voice,
}

/// The precedence of `tid`'s access category.
pub(crate) const fn precedence(tid: WmmUserPriority) -> Precedence {
    use oer_protocols_ieee80211_wire::qos::WmmAccessCategory as Ac;
    match tid.access_category() {
        Ac::Voice => Precedence::Voice,
        Ac::Video => Precedence::Video,
        Ac::BestEffort => Precedence::BestEffort,
        Ac::Background => Precedence::Background,
    }
}

#[cfg(test)]
mod tests;
