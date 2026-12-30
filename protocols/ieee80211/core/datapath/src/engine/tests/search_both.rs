//! Every order of the events of a station and an access point beside each other over one
//! port: what one of them does, and what its data's stop does, against the other.
//!
//! Two searches, since the two halves share nothing but the parts. [`air`]: both interfaces'
//! chains go one after the other on one hardware queue, a client sleeps, a frame misses, either
//! data stops. [`ring`]: both interfaces' units lie in one set of places, wait for one network
//! and are ordered by their own reorders.
//!
//! Each world keeps its own record of what it offered and what became of it, and holds the
//! engine to it through what the port and the network show. What a search must have reached
//! is named: properties that hold of the worlds visited say nothing of those the world
//! never offered.

use super::both::{
    BothEngine, Layout, OWN, both, ends, flowing, has_stopped, linked, start_access_point,
    start_station, stop_one, to_own, went,
};
use super::receive::{addba, data, meta, qos_data};
use super::*;
use oer_protocols_ieee80211_wire::fuzz::XorShift;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::string::String;

/// One of the two interfaces.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Side {
    Station,
    AccessPoint,
}

use Side::{AccessPoint, Station};

const SIDES: [Side; 2] = [Station, AccessPoint];

impl Side {
    const fn other(self) -> Self {
        match self {
            Station => AccessPoint,
            AccessPoint => Station,
        }
    }

    /// Whose an MSDU or a tag of the world is, by its number.
    const fn of(id: u32) -> Self {
        if id < 100 { Station } else { AccessPoint }
    }

    /// The first number of its MSDUs and tags.
    const fn first(self) -> u32 {
        match self {
            Station => 1,
            AccessPoint => 101,
        }
    }
}

/// Stop the interface of `$side`, by its command.
macro_rules! stop {
    ($world:expr, $side:expr) => {{
        let around = &mut $world.around;
        let _ = match $side {
            Station => stop_one!($world.engine, around, station),
            AccessPoint => stop_one!($world.engine, around, access_point),
        };
    }};
}

/// A path's end: the problems of its last step, the moves it leaves, the state, and what the
/// path reached.
pub(super) struct Visit<M, F> {
    pub problems: Vec<&'static str>,
    pub moves: Vec<M>,
    pub key: String,
    pub reached: Vec<F>,
}

/// How far a search goes. A search that takes long has two tests: one of the ordinary run, over every
/// order of so many first moves, and one that is ignored there and that the daily CI runs, over every
/// order whole, at its own bounds or at wider ones that have them.
///
/// A search takes the shorter orders first, so a state is met by its shortest one: none that so many moves
/// reach is missed, and a problem is shown by the fewest moves that make it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Reach {
    Moves(usize),
    Whole,
}

impl Reach {
    /// Whether an order of `moves` goes on.
    pub(super) const fn goes_on(self, moves: usize) -> bool {
        match self {
            Self::Moves(most) => moves < most,
            Self::Whole => true,
        }
    }
}

/// The states that a search saw, each by 128 bits of its key and not by the key, which is some kilobytes. Two states of
/// the same bits would be taken for one, and what lies behind the second would go unseen: of 300 000 states that is less
/// likely than one in 10^27.
#[derive(Default)]
pub(super) struct Seen(HashSet<[u64; 2]>);

impl Seen {
    /// Whether the state of `key` is new.
    pub(super) fn insert(&mut self, key: &str) -> bool {
        let half = |salt: u8| {
            let mut hasher = DefaultHasher::new();
            (salt, key).hash(&mut hasher);
            hasher.finish()
        };
        self.0.insert([half(0), half(1)])
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
}

/// Every order of the moves `replay` offers, as far as `reach`, within `ceiling` states; none finds a
/// problem and each of `must` is reached.
pub(super) fn search<M: Copy + core::fmt::Debug, F: Copy + core::fmt::Debug + PartialEq>(
    name: &str,
    ceiling: usize,
    must: &[F],
    reach: Reach,
    replay: impl Fn(&[M]) -> Visit<M, F>,
) {
    let mut seen = Seen::default();
    let mut found: BTreeMap<&'static str, String> = BTreeMap::new();
    let mut missing = must.to_vec();
    let mut ahead = VecDeque::from([Vec::new()]);
    let mut ways = 0_usize;
    while let Some(path) = ahead.pop_front() {
        let visit = replay(&path);
        ways += 1;
        missing.retain(|fact| !visit.reached.contains(fact));
        for problem in visit.problems {
            found
                .entry(problem)
                .or_insert_with(|| std::format!("{path:?}"));
        }
        if !seen.insert(&visit.key) {
            continue;
        }
        assert!(
            seen.len() <= ceiling,
            "the search passed its ceiling, missing {missing:?}, with {found:#?}"
        );
        if !reach.goes_on(path.len()) {
            continue;
        }
        for action in visit.moves {
            let mut child = path.clone();
            child.push(action);
            ahead.push_back(child);
        }
    }
    if reach != Reach::Whole {
        for (problem, path) in drawn(&replay) {
            found.entry(problem).or_insert(path);
        }
    }
    std::println!("search of {name}: {} states, {ways} ways", seen.len());
    assert!(found.is_empty(), "{found:#?}");
    assert!(missing.is_empty(), "the search did not reach {missing:?}");
}

/// The moves that [`drawn`] makes for one search: more than ten searches draw.
const DRAWN: usize = 1_000;
/// And on one path at the most: some worlds never come to an end.
const LONGEST: usize = 60;

/// Paths of drawn moves, each to its end or to [`LONGEST`], until so many moves were made: behind the first ones, where a
/// short search stops, the engine's decisions are held against their old forms too.
fn drawn<M: Copy + core::fmt::Debug, F>(
    replay: &impl Fn(&[M]) -> Visit<M, F>,
) -> Vec<(&'static str, String)> {
    let mut draws = XorShift::new(0x0007_5706);
    let mut problems = Vec::new();
    let mut made = 0;
    while made < DRAWN {
        let mut path = Vec::new();
        loop {
            let visit = replay(&path);
            let of = |problem| (problem, std::format!("{path:?}"));
            problems.extend(visit.problems.into_iter().map(of));
            if visit.moves.is_empty() || path.len() == LONGEST || made == DRAWN {
                break;
            }
            path.push(visit.moves[draws.below(visit.moves.len())]);
            made += 1;
        }
    }
    problems
}

/// Of the hardware queue both send on.
mod air {
    use super::*;

    /// The one instant of the world.
    const NOW: u64 = 1_000;
    /// MSDUs an interface is offered, and as many in the wide bounds.
    pub(super) const OFFERS: u32 = 2;
    pub(super) const OFFERS_WIDE: u32 = 3;
    /// Chains that miss.
    const LOSSES: u8 = 1;
    /// Holds of the client.
    const HOLDS: u8 = 1;
    /// The times that an interface which stopped begins again.
    const STARTS: u8 = 1;
    /// The most chains of the other interface that a peer which asks sees begin. It may be two ahead: the one that
    /// was on the air as the other began to ask, and the one made ready behind it, which nobody's debt takes back.
    /// Two level them, a missed one as well as another, for it cost the air as much. At the same air what lies goes
    /// before what the network still holds: that is the third, and behind it the peer had less.
    const PATIENCE: u32 = 3;
    /// The most chains that the air one interface had is ahead of the other's, whoever is ahead, so that each has half
    /// of it for as long as both ask:
    ///
    /// - a debt grows only while the other one waits, and there is none where nobody does;
    /// - who asks for nothing saves nothing up: what it was owed is gone, and what it owes it owes still. Who is
    ///   stopped asks for nothing, so a stop is no case of its own;
    /// - what is on the air as a count begins counts for its own, once the other asks.
    ///
    /// Each chain here is one frame of one length at one rate, a missed one too, so chains count the air.
    const LEAD: i32 = 2;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) enum Move {
        /// The network has another MSDU for the interface's peer.
        Offers(Side),
        /// The chain on the air ends, delivered or missed.
        Ends(bool),
        Hold,
        Release,
        Stop(Side),
        /// The interface, whose stop has ended, begins again on its places.
        Starts(Side),
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) enum Fact {
        /// A chain of one went right after the other's, and the other's again after it.
        InTurns,
        /// A frame missed, and the other's chain went before its second attempt.
        PastAMissedOne,
        /// The client slept with data waiting, and the station's chain went.
        PastASleeper,
        /// One had two chains more than the other, and both asked.
        TwoAhead,
        /// The data stopped with its chain on the air, and the other's went at its end.
        StoppedOnTheAir(Side),
        /// It stopped with a frame laid behind the other's chain.
        StoppedLaid(Side),
        /// It stopped as something of it waited at the network.
        StoppedWaiting(Side),
        /// It began again with the other's chain on the air, and a chain of it went since.
        BeganAgainBesideAChain(Side),
    }

    pub(super) const MUST: [Fact; 12] = [
        Fact::TwoAhead,
        Fact::BeganAgainBesideAChain(Station),
        Fact::BeganAgainBesideAChain(AccessPoint),
        Fact::InTurns,
        Fact::PastAMissedOne,
        Fact::PastASleeper,
        Fact::StoppedOnTheAir(Station),
        Fact::StoppedOnTheAir(AccessPoint),
        Fact::StoppedLaid(Station),
        Fact::StoppedLaid(AccessPoint),
        Fact::StoppedWaiting(Station),
        Fact::StoppedWaiting(AccessPoint),
    ];

    /// What a chain of `side` adds to the station's lead.
    const fn ahead(side: Side) -> i32 {
        match side {
            Station => 1,
            AccessPoint => -1,
        }
    }

    struct World<'w, 'id> {
        engine: &'w mut BothEngine<'w, 'id>,
        around: Around<'id, Layout>,
        /// MSDUs an interface is offered in all, and was.
        offers: u32,
        offered: BTreeMap<Side, u32>,
        losses: u8,
        holds: u8,
        held: bool,
        stopped: BTreeSet<Side>,
        /// Those of them whose stop was told as ended.
        ended: BTreeSet<Side>,
        /// The times that an interface may begin again.
        starts: u8,
        /// The interfaces that began again beside a chain of the other's, and sent nothing since.
        began: BTreeSet<Side>,
        /// The chains of the other each side saw since it asks.
        passed: BTreeMap<Side, u32>,
        /// The station's chains less the access point's, for as long as one of them asks. Who asks nothing gathers no
        /// credit: what the other sends meanwhile takes from what that one is behind, and no more.
        lead: i32,
        /// Who asked behind the last move.
        asked: BTreeSet<Side>,
        /// The one whose chain on the air began while the other asked nothing, past what it was behind. It counts
        /// once the other asks beside it.
        alone: Option<Side>,
        /// The chains seen so far, and the interface whose stopped chain is out.
        chains: usize,
        out_at_stop: Option<Side>,
        missed: Option<Side>,
        reached: Vec<Fact>,
        problems: Vec<&'static str>,
    }

    impl World<'_, '_> {
        fn on_air(&self) -> Option<Side> {
            if !self.around.port.state().on_air {
                return None;
            }
            went(&self.around).last().map(|id| Side::of(*id))
        }

        /// The MSDUs of `side` in the port, but those of the chain on the air.
        fn laid(&self, side: Side) -> Vec<u32> {
            let mut laid: Vec<u32> = laid(&self.around);
            laid.retain(|id| Side::of(*id) == side);
            if self.on_air() == Some(side) {
                let out = went(&self.around).last().copied();
                laid.retain(|id| Some(*id) != out);
            }
            laid
        }

        fn waiting(&self, side: Side) -> Vec<u32> {
            let mut waiting = self.around.net.offered();
            waiting.retain(|id| Side::of(*id) == side);
            waiting
        }

        fn goes(&self, side: Side) -> bool {
            !self.stopped.contains(&side) && !(self.held && side == AccessPoint)
        }

        fn asks(&self, side: Side) -> bool {
            self.goes(side) && !(self.laid(side).is_empty() && self.waiting(side).is_empty())
        }

        fn moves(&self) -> Vec<Move> {
            let mut moves = Vec::new();
            for side in SIDES {
                if self.ended.contains(&side) && self.starts > 0 {
                    moves.push(Move::Starts(side));
                }
                if self.stopped.contains(&side) {
                    continue;
                }
                if self.offered[&side] < self.offers {
                    moves.push(Move::Offers(side));
                }
                moves.push(Move::Stop(side));
            }
            if self.on_air().is_some() {
                moves.push(Move::Ends(true));
                if self.losses > 0 {
                    moves.push(Move::Ends(false));
                }
            }
            if !self.stopped.contains(&AccessPoint) {
                match self.held {
                    true => moves.push(Move::Release),
                    false if self.holds > 0 => moves.push(Move::Hold),
                    false => {}
                }
            }
            moves
        }

        fn apply(&mut self, action: Move) {
            // No time passes: no MSDU lives long enough to end by it, and the moment one was
            // laid is history.
            self.around.micros = NOW;
            match action {
                Move::Offers(side) => {
                    let offered = self.offered.get_mut(&side).unwrap();
                    let id = side.first() + *offered;
                    *offered += 1;
                    let to = match side {
                        Station => ACCESS_POINT_ADDRESS,
                        AccessPoint => CLIENT_A,
                    };
                    self.around.net.offer(id, WmmUserPriority::UP0, to);
                    let _ = self.engine.offered(&mut self.around.turn());
                }
                Move::Ends(delivered) => {
                    let of = self.on_air();
                    if !delivered {
                        self.losses -= 1;
                        self.missed = of;
                    }
                    let air = if delivered { Air::Ack } else { Air::NoAck };
                    ends(&mut *self.engine, &mut self.around, air);
                    if let Some(side) = self.out_at_stop.take()
                        && self.on_air() == Some(side.other())
                    {
                        self.reached.push(Fact::StoppedOnTheAir(side));
                    }
                }
                Move::Hold => {
                    self.held = true;
                    self.holds -= 1;
                    let around = &mut self.around;
                    linked!(self.engine, 0, |mut client| {
                        let _ = client.hold(&mut around.turn());
                    });
                }
                Move::Release => {
                    self.held = false;
                    let around = &mut self.around;
                    linked!(self.engine, 0, |mut client| {
                        let _ = client.release(&mut around.turn());
                    });
                }
                Move::Stop(side) => self.stop(side),
                Move::Starts(side) => self.starts_again(side),
            }
            self.ends_told();
            self.check();
        }

        /// The stops that ended: each once nothing of its interface is on the air, and no later.
        fn ends_told(&mut self) {
            for side in SIDES {
                if !self.stopped.contains(&side) || self.ended.contains(&side) {
                    continue;
                }
                let around = &mut self.around;
                let ended = match side {
                    Station => has_stopped!(self.engine, around, station),
                    AccessPoint => has_stopped!(self.engine, around, access_point),
                };
                if ended == (self.on_air() == Some(side)) {
                    self.problems
                        .push("B6 a stop ended beside its chain, or not at once behind it");
                }
                if ended {
                    self.ended.insert(side);
                }
            }
        }

        /// The interface of `side` begins again, whatever the other does meanwhile.
        fn starts_again(&mut self, side: Side) {
            // A path of its own may have more of them than the search.
            self.starts = self.starts.saturating_sub(1);
            let other = side.other();
            if self.on_air() == Some(other) {
                self.began.insert(side);
            }
            let before = (self.laid(other), self.waiting(other), self.on_air());
            match side {
                Station => start_station(&mut *self.engine, &mut self.around),
                AccessPoint => {
                    start_access_point(&mut *self.engine, &mut self.around);
                    self.held = false;
                }
            }
            self.stopped.remove(&side);
            self.ended.remove(&side);
            if before != (self.laid(other), self.waiting(other), self.on_air()) {
                self.problems
                    .push("B7 a start moved something of the other's");
            }
        }

        fn stop(&mut self, side: Side) {
            let other = side.other();
            let before = (self.laid(other), self.waiting(other), self.on_air());
            if before.2 == Some(side) {
                self.out_at_stop = Some(side);
            }
            if !self.laid(side).is_empty() {
                self.reached.push(Fact::StoppedLaid(side));
            }
            if !self.waiting(side).is_empty() {
                self.reached.push(Fact::StoppedWaiting(side));
            }
            stop!(self, side);
            self.stopped.insert(side);
            if !(self.laid(side).is_empty() && self.waiting(side).is_empty()) {
                self.problems.push("B4 a stop left something of its own");
            }
            // What was laid of the other is laid, or its first went on the air; what
            // waited waits, or was laid.
            let mut held = self.laid(other);
            held.extend(self.waiting(other));
            if self.on_air() == Some(other) {
                held.extend(went(&self.around).last());
            }
            let (laid, waiting, _) = before;
            if laid.iter().chain(&waiting).any(|id| !held.contains(id)) {
                self.problems
                    .push("B5 a stop took something of the other's");
            }
        }

        fn check(&mut self) {
            let went = went(&self.around);
            for (before, id) in (self.chains..).zip(&went[self.chains..]) {
                let side = Side::of(*id);
                if self.stopped.contains(&side) || (self.held && side == AccessPoint) {
                    self.problems
                        .push("B1 a chain of a stopped or a sleeping peer began");
                }
                if self.held && side == Station && !self.waiting(AccessPoint).is_empty() {
                    self.reached.push(Fact::PastASleeper);
                }
                if self.missed == Some(side.other()) && self.goes(side.other()) {
                    self.reached.push(Fact::PastAMissedOne);
                }
                self.missed = None;
                let sides = went[..before].iter().rev().take(2).map(|id| Side::of(*id));
                if sides.eq([side.other(), side]) {
                    self.reached.push(Fact::InTurns);
                }
                if self.began.remove(&side) {
                    self.reached.push(Fact::BeganAgainBesideAChain(side));
                }
                self.passed.insert(side, 0);
                *self.passed.get_mut(&side.other()).unwrap() += 1;
                let lead = self.lead + ahead(side);
                self.alone = None;
                self.lead = match self.asked.contains(&side.other()) {
                    true => lead,
                    false if lead * ahead(side) > 0 => {
                        self.alone = Some(side);
                        0
                    }
                    false => lead,
                };
            }
            self.chains = went.len();
            self.asked = SIDES.into_iter().filter(|side| self.asks(*side)).collect();
            // What it was owed is gone with who asks for nothing, and all is where nobody asks.
            let owed = match self.lead.signum() {
                1 => Some(AccessPoint),
                -1 => Some(Station),
                _ => None,
            };
            if self.asked.is_empty() || owed.is_some_and(|side| !self.asked.contains(&side)) {
                self.lead = 0;
                self.alone = self.on_air();
            }
            if let Some(side) = self.alone
                && self.on_air() == Some(side)
                && self.asked.contains(&side.other())
            {
                self.lead += ahead(side);
                self.alone = None;
            }
            let behind = match self.lead > 0 {
                true => AccessPoint,
                false => Station,
            };
            if self.lead.abs() > LEAD && self.asked.contains(&behind) {
                self.problems
                    .push("B8 one interface is further ahead than two chains of one that asks");
            }
            if self.lead.abs() == LEAD {
                self.reached.push(Fact::TwoAhead);
            }
            let published = self.around.port.published();
            if published.windows(2).any(|two| two[0].rate != two[1].rate) {
                self.problems.push("two chains cost not the same air");
            }
            for side in SIDES {
                if !self.asks(side) {
                    self.passed.insert(side, 0);
                    continue;
                }
                if self.on_air().is_none() {
                    self.problems.push("B2 who asks waits beside a free queue");
                }
                if self.passed[&side] > PATIENCE {
                    self.problems
                        .push("B3 one interface waits for more than its turn");
                }
            }
        }

        fn key(&self) -> String {
            std::format!(
                "{:?}|{:?} {} {:?}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}",
                self.offered,
                self.ended,
                self.starts,
                self.began,
                self.losses,
                self.holds,
                self.held,
                self.stopped,
                (&self.passed, self.lead, self.alone, &self.asked),
                self.out_at_stop,
                self.missed,
                went(&self.around).iter().rev().take(2).collect::<Vec<_>>(),
                self.around.net.key(),
                self.engine.key(),
                self.around.port.state_key()
            )
        }
    }

    pub(super) fn replay(offers: u32, path: &[Move]) -> Visit<Move, Fact> {
        running::<Layout, _>(|run| {
            let mut slot = Ground::new();
            let (engine, around, _) = both(run, &mut slot);
            super::super::lists::transmissions(engine, 2);
            let mut world = World {
                engine,
                around,
                offers,
                offered: SIDES.map(|side| (side, 0)).into(),
                losses: LOSSES,
                holds: HOLDS,
                held: false,
                stopped: BTreeSet::new(),
                ended: BTreeSet::new(),
                starts: STARTS,
                began: BTreeSet::new(),
                passed: SIDES.map(|side| (side, 0)).into(),
                lead: 0,
                alone: None,
                asked: BTreeSet::new(),
                chains: 0,
                out_at_stop: None,
                missed: None,
                reached: Vec::new(),
                problems: Vec::new(),
            };
            for (index, action) in path.iter().enumerate() {
                if index + 1 == path.len() {
                    world.problems.clear();
                }
                world.apply(*action);
            }
            Visit {
                moves: world.moves(),
                key: world.key(),
                problems: core::mem::take(&mut world.problems),
                reached: core::mem::take(&mut world.reached),
            }
        })
    }
}

/// Of the ring, the places and the network both receive through.
mod ring {
    use super::*;

    /// The port's places and the receive window.
    const P: usize = 4;
    const W: usize = 3;
    /// The numbers that come of an interface, in any order that is inside its window.
    const NUMBERS: [u16; 3] = [1, 0, 2];
    /// Those of the access point's second client, each ten more than it is sent with.
    const SECOND: [u16; 3] = [11, 10, 12];
    /// Frames that come, both interfaces' and nobody's; in the wide bounds as many as there are
    /// places.
    pub(super) const FRAMES: usize = 3;
    pub(super) const FRAMES_WIDE: usize = 4;
    /// The station's frame behind a hole, then its stop: what a stopped interface's agreement
    /// is to the other, whose two clients fill the places afterwards.
    pub(super) const OVER_A_HOLE: [Move; 2] = [Move::Lands(Station, 1), Move::Stop(Station)];
    /// How far behind a bound its move goes, in microseconds: two holes whose moments this move parts are further apart
    /// than a bound, so that nothing that began to wait at the first one's gap comes to its bound beside another move.
    const BEHIND: u64 = 500;
    /// Copies the network makes room for, one after another.
    const COPIES: u8 = 2;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) enum Move {
        /// The frame of this number comes.
        Lands(Side, u16),
        /// A frame to our access point's address that says it is from the DS.
        LandsNobodys,
        /// The network has room for one more copy.
        Room,
        /// The deadline of the first hole.
        Gap,
        /// The bound of the last that waits for the network, so that no bound falls into another move.
        Late,
        Stop(Side),
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) enum Fact {
        /// Units of both waited for the network.
        BothWaited,
        /// The data stopped with a unit that waited before one of the other's.
        StoppedBefore(Side),
        /// The same behind one of the other's.
        StoppedBehind(Side),
        /// It stopped over what its reorder retained, the other's retaining too.
        StoppedOverItsReorder(Side),
        /// The other's frame took the last place, and this one's hole gave way.
        ThisHoleGaveWay(Side),
        /// A frame came for an interface whose data had stopped, or for none.
        Foreign,
        /// A hole's time ran out as the other's was open.
        GapBesideTheOthers,
        /// A unit that waits took the last place.
        EveryPlaceTaken,
    }

    pub(super) const MUST: [Fact; 11] = [
        Fact::BothWaited,
        Fact::StoppedBefore(Station),
        Fact::StoppedBefore(AccessPoint),
        Fact::StoppedBehind(Station),
        Fact::StoppedBehind(AccessPoint),
        Fact::StoppedOverItsReorder(Station),
        Fact::StoppedOverItsReorder(AccessPoint),
        Fact::ThisHoleGaveWay(Station),
        Fact::ThisHoleGaveWay(AccessPoint),
        Fact::Foreign,
        Fact::GapBesideTheOthers,
    ];

    struct World<'w, 'id> {
        engine: &'w mut BothEngine<'w, 'id, 8, P, W>,
        around: Around<'id, Layout, P>,
        /// The frames that may come yet, and the numbers of the access point's.
        frames: usize,
        clients: Vec<u16>,
        copies: u8,
        landed: Vec<(Side, u16)>,
        strays: usize,
        stopped: BTreeSet<Side>,
        /// The tags the network got.
        got: Vec<u32>,
        /// Since when the window of each peer, a ten of the tags, waits for its hole, with
        /// something retained behind it.
        holes: BTreeMap<u32, u64>,
        /// Since when each that waits for the network does.
        since: BTreeMap<u32, u64>,
        reached: Vec<Fact>,
        problems: Vec<&'static str>,
    }

    fn tag(side: Side, number: u16) -> u32 {
        side.first() + u32::from(number)
    }

    impl World<'_, '_> {
        /// The tags of what waits for the network, in its order.
        fn waiting(&self) -> Vec<u32> {
            let places = self.engine.receive.waiting_places().into_iter();
            places
                .filter_map(|place| self.around.port.place_bytes(place)?.last().copied())
                .map(u32::from)
                .collect()
        }

        /// The tags in the port's places, whoever holds them there.
        fn placed(&self) -> Vec<u32> {
            let places = self.around.port.held_places().into_iter();
            places
                .filter_map(|place| self.around.port.place_bytes(place)?.last().copied())
                .map(u32::from)
                .collect()
        }

        /// The numbers of `side` behind a hole: the network got none after it.
        fn retained(&self, side: Side) -> Vec<u32> {
            let waits = self.waiting();
            let mut placed = self.placed();
            placed.retain(|tag| Side::of(*tag) == side && !waits.contains(tag));
            placed
        }

        /// Since when the oldest hole of `side` is open.
        fn hole(&self, side: Side) -> Option<u64> {
            let holes = self.holes.iter();
            holes
                .filter(|(peer, _)| Side::of(**peer * 10) == side)
                .map(|(_, since)| *since)
                .min()
        }

        fn a_hole_of_each(&self) -> bool {
            SIDES.iter().all(|side| self.hole(*side).is_some())
        }

        fn came(&self, side: Side) -> usize {
            self.landed.iter().filter(|(of, _)| *of == side).count()
        }

        fn moves(&self) -> Vec<Move> {
            let mut moves = Vec::new();
            // Nobody reads the ring any more.
            if self.stopped.len() == SIDES.len() {
                return moves;
            }
            if self.landed.len() + self.strays < self.frames {
                for side in SIDES {
                    let numbers = match side {
                        Station => &NUMBERS[..],
                        AccessPoint => &self.clients,
                    };
                    moves.extend(
                        numbers
                            .iter()
                            .filter(|number| !self.landed.contains(&(side, **number)))
                            .map(|number| Move::Lands(side, *number)),
                    );
                }
                if self.strays == 0 {
                    moves.push(Move::LandsNobodys);
                }
            }
            if self.copies > 0 {
                moves.push(Move::Room);
            }
            if !self.holes.is_empty() {
                moves.push(Move::Gap);
            }
            if !self.waiting().is_empty() {
                moves.push(Move::Late);
            }
            for side in SIDES {
                if !self.stopped.contains(&side) && self.came(side) > 0 {
                    moves.push(Move::Stop(side));
                }
            }
            moves
        }

        fn apply(&mut self, action: Move) {
            let refused = self.engine.rx_refusals();
            let holes = SIDES.map(|side| (side, self.retained(side)));
            let waited = self.waiting();
            let of_it = |tag: &&u32| matches!(action, Move::Stop(side) if Side::of(**tag) == side);
            let held = self.placed().iter().filter(of_it).count();
            let before = self.got.len();
            match action {
                Move::Lands(side, number) => {
                    let frame = qos_data(number % 10, u8::try_from(tag(side, number)).unwrap());
                    let frame = match side {
                        Station => frame,
                        AccessPoint if number < 10 => to_own(CLIENT_A, frame),
                        AccessPoint => to_own(CLIENT_B, frame),
                    };
                    self.landed.push((side, number));
                    self.around.port.land(&frame, meta());
                    let _ = self.engine.received(&mut self.around.turn());
                }
                Move::LandsNobodys => {
                    self.strays += 1;
                    let mut frame = data(7, receive::IPV4, 99);
                    frame[4..10].copy_from_slice(&OWN);
                    self.around.port.land(&frame, meta());
                    let _ = self.engine.received(&mut self.around.turn());
                }
                Move::Room => {
                    self.copies -= 1;
                    self.around.net.copy_room += 1;
                    let _ = self.engine.returned(&mut self.around.turn());
                }
                Move::Gap => {
                    let first = self.holes.values().min().copied().unwrap();
                    if self.a_hole_of_each() {
                        self.reached.push(Fact::GapBesideTheOthers);
                    }
                    // What waits for the network is older than any bound of it then, but for
                    // the network's own room: it is refused, late.
                    self.around.micros =
                        self.around.micros.max(first + POLICY.gap.get().as_micros());
                    let _ = self.engine.due(&mut self.around.turn());
                }
                Move::Late => {
                    let last = self.since.values().max().copied().unwrap();
                    self.around.micros = last + LATE.as_micros() + BEHIND;
                    let _ = self.engine.due(&mut self.around.turn());
                }
                Move::Stop(side) => self.stop(side),
            }
            self.read();
            self.check(action, (&holes, &waited), refused);
            let held = held - self.got[before..].iter().filter(of_it).count();
            self.counts(action, refused, u16::try_from(held).unwrap());
        }

        fn stop(&mut self, side: Side) {
            let order = self.waiting();
            let sides: Vec<Side> = order.iter().map(|tag| Side::of(*tag)).collect();
            for pair in sides.windows(2) {
                if pair == [side, side.other()] {
                    self.reached.push(Fact::StoppedBefore(side));
                }
                if pair == [side.other(), side] {
                    self.reached.push(Fact::StoppedBehind(side));
                }
            }
            if self.a_hole_of_each() {
                self.reached.push(Fact::StoppedOverItsReorder(side));
            }
            let kept: Vec<u32> = self.placed();
            let before = self.got.len();
            stop!(self, side);
            self.read();
            // Its peers leave one behind another. What waits for a hole whose time is over as that begins goes
            // to the network as ever, of a peer that has not left yet.
            for tag in &self.got[before..] {
                let over = |since: &u64| since + POLICY.gap.get().as_micros() <= self.around.micros;
                if Side::of(*tag) == side && !self.holes.get(&(tag / 10)).is_some_and(over) {
                    self.problems.push("R1 a stop delivered what waited");
                }
            }
            self.stopped.insert(side);
            if self.placed().iter().any(|tag| Side::of(*tag) == side) {
                self.problems.push("R3 a stop left a unit of its own");
            }
            // The other's go on, or are where they were.
            self.read();
            let placed = self.placed();
            if kept.iter().any(|tag| {
                Side::of(*tag) != side && !placed.contains(tag) && !self.got.contains(tag)
            }) {
                self.problems.push("R3 a stop took a unit of the other's");
            }
        }

        /// What the network got since the last look.
        fn read(&mut self) {
            for got in &self.around.net.received[self.got.len()..] {
                let Got::Copied(frame) = got else {
                    panic!("the network borrows nothing here");
                };
                let tag = u32::from(*frame.last().unwrap());
                if self.stopped.contains(&Side::of(tag)) {
                    self.problems
                        .push("R1 a frame of a stopped interface was delivered");
                }
                if self.got.contains(&tag) {
                    self.problems.push("R1 a frame was delivered twice");
                }
                // A peer's tags are a ten of their own.
                let before = self.got.iter().filter(|of| **of / 10 == tag / 10);
                if before.max().is_some_and(|last| *last > tag) {
                    self.problems.push("R1 a peer's data left its order");
                }
                self.got.push(tag);
            }
        }

        /// What went to nobody is counted: a frame that was for no interface, and the `held` units
        /// that a stopped interface had. A frame that comes for that one later is of no linked peer:
        /// it goes back, and nothing counts it.
        fn counts(&mut self, action: Move, before: RxRefusals, held: u16) {
            let now = self.engine.rx_refusals();
            let foreign = u16::from(action == Move::LandsNobodys);
            if now.foreign != before.foreign + foreign {
                self.problems
                    .push("R4 a frame that was for nobody is miscounted");
            }
            let of_a_stop = |of: RxRefusals| of.no_link + of.link_held;
            if of_a_stop(now) != of_a_stop(before) + held {
                self.problems
                    .push("R5 a stop's units are not each counted once");
            }
            if foreign > 0 || matches!(action, Move::Lands(side, _) if self.stopped.contains(&side))
            {
                self.reached.push(Fact::Foreign);
            }
        }

        fn check(
            &mut self,
            action: Move,
            (before, waited): (&[(Side, Vec<u32>); 2], &[u32]),
            refused: RxRefusals,
        ) {
            let waits = self.waiting();
            // The last place is a waiting unit's, and only while the ring is left and that unit has its bound.
            if self.around.port.held_places().len() >= P {
                let bound = self.around.micros + LATE.as_micros();
                let bounded = self
                    .engine
                    .deadline()
                    .is_some_and(|at| at <= Instant::from_micros(bound));
                if waits.is_empty() || !bounded || self.engine.reading() != Reading::Drains {
                    self.problems
                        .push("R2 no place is free, and no bound of one that waits frees it");
                }
                self.reached.push(Fact::EveryPlaceTaken);
            }
            // It is free again as the network has room, and as the bound is over.
            let left = waited.iter().filter(|tag| !waits.contains(tag)).count();
            match action {
                Move::Room if !waited.is_empty() && left == 0 => self
                    .problems
                    .push("R2 the network has room, and nobody that waited went"),
                _ => {}
            }
            let now = self.around.micros;
            self.since.retain(|tag, _| waits.contains(tag));
            for tag in &waits {
                self.since.entry(*tag).or_insert(now);
            }
            if self
                .since
                .values()
                .any(|since| since + LATE.as_micros() <= now)
            {
                self.problems.push("R2 one waits yet whose bound is over");
            }
            if SIDES
                .iter()
                .all(|side| waits.iter().any(|tag| Side::of(*tag) == *side))
            {
                self.reached.push(Fact::BothWaited);
            }
            // The last place: what an interface retained went on without its hole's frame and
            // without its time. Its hole was the oldest.
            if let Move::Lands(landed, number) = action {
                for (side, retained) in before {
                    let went = !retained.is_empty()
                        && retained
                            .iter()
                            .any(|tag| !self.retained(*side).contains(tag));
                    let closes = *side == landed
                        && number % 10 < 2
                        && !retained.contains(&tag(landed, number));
                    if !went || closes {
                        continue;
                    }
                    if *side != landed {
                        self.reached.push(Fact::ThisHoleGaveWay(*side));
                    }
                    let (own, others) = (self.hole(*side), self.hole(side.other()));
                    if let (Some(own), Some(others)) = (own, others)
                        && others < own
                    {
                        self.problems.push("R5 a younger hole gave way");
                    }
                }
            }
            // A window that went on waits for another hole, from now: it let go of what it
            // retained, or its hole's own frame came and was not refused as an old one.
            let retained: Vec<u32> = SIDES.iter().flat_map(|side| self.retained(*side)).collect();
            let old = self.engine.rx_refusals().reorder != refused.reorder;
            let now = self.around.micros;
            for peer in SIDES
                .iter()
                .flat_map(|side| [side.first() / 10, side.first() / 10 + 1])
            {
                let of = |tag: &&u32| **tag / 10 == peer;
                let mut held = before.iter().flat_map(|(_, held)| held).filter(of);
                let went_on = held.any(|tag| !retained.contains(tag))
                    || matches!(action, Move::Lands(side, number)
                        if of(&&tag(side, number)) && !old && !retained.contains(&tag(side, number)));
                if !retained.iter().any(|tag| of(&tag)) {
                    self.holes.remove(&peer);
                } else if went_on {
                    self.holes.insert(peer, now);
                } else {
                    let _: &mut u64 = self.holes.entry(peer).or_insert(now);
                }
            }
        }

        fn key(&self) -> String {
            // The holes in their order; their times are history.
            let mut holes: Vec<_> = self.holes.iter().map(|(peer, at)| (*at, *peer)).collect();
            holes.sort_unstable();
            let holes: Vec<u32> = holes.into_iter().map(|(_, peer)| peer).collect();
            // Of what came and what went the set is read, and each interface's last.
            let landed: BTreeSet<_> = self.landed.iter().collect();
            let got: BTreeSet<_> = self.got.iter().collect();
            std::format!(
                "{}|{landed:?}|{}|{:?}|{got:?}|{holes:?}|{}|{}|{}",
                self.copies,
                self.strays,
                self.stopped,
                self.around.net.copy_room,
                self.engine.key(),
                self.around.port.state_key()
            )
        }
    }

    pub(super) fn replay(frames: usize, path: &[Move]) -> Visit<Move, Fact> {
        replay_of(path, frames, &[], false)
    }

    /// The orders of `frames` behind [`OVER_A_HOLE`], whose own frame is one more.
    pub(super) fn replay_over_a_hole(frames: usize, path: &[Move]) -> Visit<Move, Fact> {
        let path = [&OVER_A_HOLE, path].concat();
        replay_of(&path, frames + 1, &SECOND, true)
    }

    fn replay_of(path: &[Move], frames: usize, second: &[u16], agrees: bool) -> Visit<Move, Fact> {
        crate::model::running_on::<Layout, P, _>(|run| {
            let mut slot = Ground::new();
            let (engine, mut around, _) = both(run, &mut slot);
            around.net.lend_limit = 0;
            around.net.copy_room = 0;
            around.port.land(&addba(0), meta());
            around.port.land(&to_own(CLIENT_A, addba(0)), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(own_frames!(engine, around).len(), 2);
            if agrees {
                around.port.land(&to_own(CLIENT_B, addba(0)), meta());
                let _ = engine.received(&mut around.turn());
                assert_eq!(own_frames!(engine, around).len(), 1);
            }
            let mut world = World {
                engine,
                around,
                frames,
                clients: [&NUMBERS, second].concat(),
                copies: COPIES,
                landed: Vec::new(),
                strays: 0,
                stopped: BTreeSet::new(),
                got: Vec::new(),
                holes: BTreeMap::new(),
                since: BTreeMap::new(),
                reached: Vec::new(),
                problems: Vec::new(),
            };
            for (index, action) in path.iter().enumerate() {
                if index + 1 == path.len() {
                    world.problems.clear();
                }
                world.apply(*action);
            }
            Visit {
                moves: world.moves(),
                key: world.key(),
                problems: core::mem::take(&mut world.problems),
                reached: core::mem::take(&mut world.reached),
            }
        })
    }
}

/// Whatever one interface sends, misses, sleeps through or stops, the other has its turn of
/// the air and all its frames.
fn shares_the_air(offers: u32, reach: Reach) {
    let of = |path: &[air::Move]| air::replay(offers, path);
    // 121 657 states and a tenth. They were 108 999: a state holds now what each is ahead by.
    search("both, the air", 134_000, &air::MUST, reach, of);
}

/// The short run has every order of the first 6 moves.
#[test]
fn search_both_every_order_shares_the_air() {
    shares_the_air(air::OFFERS, Reach::Moves(6));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_both_every_order_shares_the_air_at_the_wide_bounds() {
    shares_the_air(air::OFFERS_WIDE, Reach::Whole);
}

/// Five stops of the access point, each inside a chain of the station's, which sends seven chains meanwhile. Behind them
/// both ask all the time: what went before a stop is nobody's debt, and each has half of the air from there on.
#[test]
fn both_share_the_air_anew_behind_stops() {
    use air::Move::{Ends, Offers, Starts, Stop};
    let point = Side::AccessPoint;
    let mut path = [Offers(Side::Station); 12].to_vec();
    path.push(Offers(point));
    for _ in 0..5 {
        path.extend([Ends(true), Stop(point), Starts(point), Offers(point)]);
    }
    path.extend([Offers(point); 9]);
    for _ in 0..14 {
        path.push(Ends(true));
        let visit = air::replay(20, &path);
        assert!(visit.problems.is_empty(), "{:?}", visit.problems);
    }
}

/// A chain of the access point's that misses, between the two that level the station's: the longest that the station
/// waits.
#[test]
fn both_a_miss_among_the_chains_that_level_makes_nobody_wait_longer() {
    use air::Move::{Ends, Offers};
    let mut path = [Offers(Side::Station); 3].to_vec();
    path.extend([Offers(Side::AccessPoint); 2]);
    path.extend([true, true, false, true, true].map(Ends));
    let visit = air::replay(air::OFFERS_WIDE, &path);
    assert!(visit.problems.is_empty(), "{:?}", visit.problems);
}

/// The station's data stopped over a hole: whatever its access point receives then, a place
/// stays free and its clients get what is theirs.
fn over_a_stopped_ones_hole(frames: usize, reach: Reach) {
    let must = [ring::Fact::Foreign];
    let of = |path: &[ring::Move]| ring::replay_over_a_hole(frames, path);
    search("both, over a hole", 120_000, &must, reach, of);
}

/// The short run has every order of the first 5 moves.
#[test]
fn search_both_every_order_over_a_stopped_ones_hole() {
    over_a_stopped_ones_hole(ring::FRAMES, Reach::Moves(5));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_both_every_order_over_a_stopped_ones_hole_at_the_wide_bounds() {
    over_a_stopped_ones_hole(ring::FRAMES_WIDE, Reach::Whole);
}

/// The last place is one's that waits, of either interface: it goes as the network has room, and at its bound where
/// that has none.
#[test]
fn both_the_last_place_is_free_again_by_room_or_by_the_bound() {
    use ring::Move::{Lands, Late, Room};
    let of_the_station = [
        Lands(Side::Station, 1),
        Lands(Side::Station, 0),
        Lands(Side::Station, 2),
        Lands(Side::AccessPoint, 1),
    ];
    let of_the_access_point = [
        Lands(Side::AccessPoint, 1),
        Lands(Side::AccessPoint, 0),
        Lands(Side::AccessPoint, 2),
        Lands(Side::AccessPoint, 11),
    ];
    for path in [of_the_station, of_the_access_point] {
        let visit = ring::replay(ring::FRAMES_WIDE, &path);
        assert!(visit.reached.contains(&ring::Fact::EveryPlaceTaken));
        assert!(visit.problems.is_empty(), "{:?}", visit.problems);
        for then in [Room, Late] {
            let mut path = path.to_vec();
            path.push(then);
            let visit = ring::replay(ring::FRAMES_WIDE, &path);
            assert!(visit.problems.is_empty(), "{then:?}: {:?}", visit.problems);
        }
    }
}

/// Whatever one interface receives, retains or stops, the other gets its frames in their
/// order, and a place stays free.
fn shares_the_places(frames: usize, reach: Reach) {
    let of = |path: &[ring::Move]| ring::replay(frames, path);
    // A hole gives way as every place is taken.
    let gives_way = |fact: &ring::Fact| matches!(fact, ring::Fact::ThisHoleGaveWay(_));
    let mut must = ring::MUST.to_vec();
    must.retain(|fact| frames == ring::FRAMES_WIDE || !gives_way(fact));
    if frames == ring::FRAMES_WIDE {
        must.push(ring::Fact::EveryPlaceTaken);
    }
    search("both, the ring", 120_000, &must, reach, of);
}

/// The short run has every order of the first 5 moves.
#[test]
fn search_both_every_order_shares_the_places() {
    shares_the_places(ring::FRAMES, Reach::Moves(5));
}

#[test]
#[ignore = "the wide bounds: run by name"]
fn search_both_every_order_shares_the_places_at_the_wide_bounds() {
    shares_the_places(ring::FRAMES_WIDE, Reach::Whole);
}
