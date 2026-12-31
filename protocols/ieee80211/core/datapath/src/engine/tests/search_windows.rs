//! Every order of a station engine's receive under four agreements, whose windows together ask for more places than one:
//! frames of four TIDs with a hole before each, the holes' own frames, and a management frame among them; the
//! network's return of what it was lent, room for a copy, the holes' gap and the head's bound.
//!
//! [`super::search_rx`] has one window and every other thing that may come between. What is asked here is what more windows
//! add: that all of them retain no more than one, that their holes stop nothing, and that what comes for a controller
//! never waits for them. The places are the product's sum: a window, what the network and the controller are lent, and one.
//!
//! The world has its own record, of what arrived and what went. The four TIDs differ in nothing, so one has its first
//! frame only behind the one before it.

use super::search_both::Reach;
use super::*;
use oer_protocols_ieee80211_testing_model::StationModel;
use std::string::String;

/// The TIDs with an agreement.
const TIDS: usize = MODEL_AGREEMENTS;
/// The data of a TID: number 0, for which 1 and 2 wait.
const NUMBERS: u16 = 3;
/// The receive window of each.
const WINDOW: usize = 3;
/// The places: one window, a unit of the network's, one of the controller's, and one through which the ring is read.
const PLACES: usize = WINDOW + 3;

/// The microseconds that a world's clock goes on meanwhile, one a turn: the round of the bound, and the one that then reads.
const TURNS: u64 = 3;

/// What may still come.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct Left {
    /// Data that arrives.
    data: usize,
    /// Management frames.
    management: usize,
    returns: usize,
    copies: usize,
    gaps: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Move {
    /// The number of a TID arrives.
    Data(usize, u16),
    Management,
    /// The network gives back what it was lent.
    Returns,
    /// It has room for a copy.
    Copies,
    /// The holes' time is over.
    Gap,
    /// So is that of what waits for the network.
    Late,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fact {
    /// As many TIDs as units may be retained had a frame behind a hole at once.
    HolesInManyWindows,
    /// A hole gave way for a place, and others stood.
    OneOfTheHolesGaveWay,
    /// The hole's own frame came behind that, and was refused.
    ItsFrameCameLate,
    /// The hole's own frame came in time, while others stood.
    OneOfTheHolesWasFilled,
    /// The controller read a management frame while the windows retained all that they may and the network had all
    /// that it is lent.
    ManagementPassed,
    /// The holes' time ended them.
    ReleasedByTheGap,
}

struct World<'w, 'id, const P: usize> {
    engine: &'w mut StationEngineOn<'w, 'id, 2, P, WINDOW>,
    around: Around<'id, StationModel, P>,
    left: Left,
    /// The data that arrived, by its TID and number: its tag is its place here, and one.
    arrived: Vec<(usize, u16)>,
    management: usize,
    /// The tags of what the network got, read as it got them: a place that came back says them no more.
    went: Vec<u8>,
    /// How many of its deliveries are read.
    read: usize,
    /// What the last section left to do.
    owed: Rest,
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
}

impl<'w, 'id, const P: usize> World<'w, 'id, P> {
    fn new(
        run: Running<'id, StationModel, P>,
        slot: &'w mut Ground<RoomOf<StationEngineOn<'w, 'id, 2, P, WINDOW>>>,
        left: Left,
    ) -> Self {
        let (engine, mut around) = station(run, slot, 4, 2, HOUR);
        around.net.lend_limit = 1;
        around.net.copy_room = 0;
        // One at a time: the search asks for the answer to each.
        around.port.set_frontier(1);
        for tid in 0..TIDS {
            around
                .port
                .land(&receive::addba_of(tid as u8, 5, 0), receive::meta());
            let _ = engine.received(&mut around.turn());
        }
        let granted = own_frames!(engine, around);
        assert_eq!(granted.len(), TIDS);
        for answer in granted {
            assert_eq!(answer[27..29], [0, 0], "{answer:?}");
        }
        Self {
            engine,
            around,
            left,
            arrived: Vec::new(),
            management: 0,
            went: Vec::new(),
            read: 0,
            owed: Rest::Event,
            reached: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn refusals(&mut self) -> RxRefusals {
        self.engine
            .interface()
            .map_or_else(RxRefusals::default, |flowing| flowing.refusals())
    }

    fn moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        let came = |tid: usize| self.arrived.iter().any(|(of, _)| *of == tid);
        if self.left.data > 0 {
            for tid in (0..TIDS).filter(|tid| *tid == 0 || came(*tid - 1)) {
                let numbers = (0..NUMBERS).filter(|number| !self.arrived.contains(&(tid, *number)));
                moves.extend(numbers.map(|number| Move::Data(tid, number)));
            }
        }
        if self.left.management > 0 {
            moves.push(Move::Management);
        }
        if self.left.returns > 0 && !self.around.net.lent.is_empty() {
            moves.push(Move::Returns);
        }
        if self.left.copies > 0 {
            moves.push(Move::Copies);
        }
        let (waiting, retained) = self.engine.rx_held();
        if self.left.gaps > 0 && retained > 0 {
            moves.push(Move::Gap);
        }
        if waiting > 0 {
            moves.push(Move::Late);
        }
        moves
    }

    /// The TIDs of which the reorder holds a frame: held in a place, and neither lent nor let go.
    fn holed(&self) -> usize {
        let went = &self.went;
        let held: Vec<(usize, u16)> = self
            .around
            .port
            .held_places()
            .into_iter()
            .filter_map(|place| self.around.port.place_bytes(place)?.last().copied())
            .filter(|tag| !went.contains(tag))
            .filter_map(|tag| self.arrived.get(usize::from(tag).checked_sub(1)?).copied())
            .collect();
        (0..TIDS)
            .filter(|tid| {
                let gone = |number| {
                    self.arrived
                        .iter()
                        .position(|one| *one == (*tid, number))
                        .is_some_and(|at| went.contains(&(at as u8 + 1)))
                };
                held.iter().any(|(of, _)| of == tid) && !gone(0) && !held.contains(&(*tid, 0))
            })
            .count()
    }

    fn apply(&mut self, action: Move) {
        let before = self.refusals();
        let holed = self.holed();
        let read = self.around.told.frames.len();
        let reads = self.engine.reading() == Reading::Reads;
        let full = self.engine.rx_held().1 == WINDOW && !self.around.net.lent.is_empty();
        self.owed = match action {
            Move::Data(tid, number) => {
                self.left.data -= 1;
                self.arrived.push((tid, number));
                let mut frame = receive::qos_data(number, self.arrived.len() as u8);
                frame[24] = tid as u8;
                self.around.port.land(&frame, receive::meta());
                self.engine.received(&mut self.around.turn())
            }
            Move::Management => {
                self.left.management -= 1;
                self.management += 1;
                self.around.port.land(
                    &receive::beacon(100 + self.management as u16),
                    receive::meta(),
                );
                self.engine.received(&mut self.around.turn())
            }
            Move::Returns => {
                self.left.returns -= 1;
                self.around.net.lent.remove(0);
                self.engine.returned(&mut self.around.turn())
            }
            Move::Copies => {
                self.left.copies -= 1;
                self.around.net.copy_room = self.around.net.copy_room.saturating_add(1);
                self.engine.returned(&mut self.around.turn())
            }
            Move::Gap => {
                self.left.gaps -= 1;
                self.around.micros += POLICY.gap.get().as_micros();
                self.engine.due(&mut self.around.turn())
            }
            Move::Late => {
                self.around.micros += LATE.as_micros();
                self.engine.due(&mut self.around.turn())
            }
        };
        self.goes();
        let now = self.refusals();
        let (_, retained) = self.engine.rx_held();
        let still = self.holed();
        let passed = action == Move::Management && self.around.told.frames.len() > read;
        let facts = [
            (Fact::HolesInManyWindows, still == WINDOW),
            (
                Fact::OneOfTheHolesGaveWay,
                matches!(action, Move::Data(_, 1..)) && still < holed && retained > 0,
            ),
            (Fact::ItsFrameCameLate, now.reorder > before.reorder),
            (
                Fact::OneOfTheHolesWasFilled,
                matches!(action, Move::Data(_, 0)) && still < holed && still > 0,
            ),
            (Fact::ManagementPassed, passed && full),
            (Fact::ReleasedByTheGap, action == Move::Gap && still < holed),
        ];
        self.reached.extend(
            facts
                .into_iter()
                .filter(|(_, is)| *is)
                .map(|(fact, _)| fact),
        );
        // What comes for a controller is read in the round that it came in, whatever holes stand and whatever the network has.
        if action == Move::Management && reads && !passed {
            self.problems.push("a management frame waits for a hole");
        }
        self.check();
    }

    /// Whether the port's receive fact stands, for an engine that reads the ring.
    fn receive_fact(&mut self) -> bool {
        use oer_protocols_ieee80211_contracts_lower_mac::PortWake;
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        let now = Instant::from_micros(self.around.micros);
        self.engine.reading() == Reading::Reads
            && self.around.port.poll_facts(&mut cx, now).rx.is_raised()
    }

    /// Read what the network got since.
    fn goes(&mut self) {
        for got in &self.around.net.received[self.read..] {
            let tag = match got {
                Got::Copied(frame) => frame.last().copied(),
                Got::Lent(place) => self
                    .around
                    .port
                    .place_bytes(*place)
                    .and_then(|bytes| bytes.last().copied()),
            };
            self.went.extend(tag);
        }
        self.read = self.around.net.received.len();
    }

    /// What holds behind every step.
    fn check(&mut self) {
        let refused = self.refusals();
        let (waiting, retained) = self.engine.rx_held();
        // The controller has read by the next turn what it was lent.
        let lent = self.around.net.lent.len() + self.around.told.up.len();
        if retained > WINDOW {
            self.problems.push("the windows retain more than one");
        }
        if self.around.port.places_held() >= P && waiting == 0 {
            self.problems.push("holes and loans have every place");
        }
        if self.around.port.places_held() != waiting + retained + lent {
            self.problems.push("a place is nobody's");
        }
        let went = &self.went;
        for tid in 0..TIDS {
            let numbers: Vec<u16> = went
                .iter()
                .filter_map(|tag| self.arrived.get(usize::from(*tag).checked_sub(1)?))
                .filter(|(of, _)| *of == tid)
                .map(|(_, number)| *number)
                .collect();
            if numbers.windows(2).any(|pair| pair[0] >= pair[1]) {
                self.problems
                    .push("a TID's data went out of its order, or twice");
            }
        }
        let counted = RxRefusals {
            late: refused.late,
            reorder: refused.reorder,
            ..RxRefusals::default()
        };
        if refused != counted {
            self.problems.push("a frame was refused for another reason");
        }
        let data = self.arrived.len() + self.management;
        let accounted = went.len()
            + waiting
            + retained
            + usize::from(refused.late)
            + usize::from(refused.reorder)
            + self.around.told.frames.len()
            + self.around.port.ring_len();
        if data != accounted {
            self.problems.push("a frame is in no place, or in two");
        }
    }

    /// Time alone, with a network that takes nothing more, brings everything out of the ring and out of the places: no order
    /// ends in one that stands.
    fn ends(&mut self) {
        let begun = self.around.micros;
        for _ in 0..4 * (P + self.arrived.len() + 1) {
            // As a pump: a round that is owed or that the port's receive fact asks for, and else the engine's instant.
            if self.owed == Rest::Round || self.receive_fact() {
                self.owed = self.engine.received(&mut self.around.turn());
            } else if let Some(at) = self.engine.deadline() {
                self.around.micros = self.around.micros.max(at.as_micros());
                self.owed = self.engine.due(&mut self.around.turn());
            } else {
                break;
            }
            self.goes();
            // The longest that a controller's frame lies in the ring, with a network that takes nothing.
            let read = self.around.told.frames.len() == self.management;
            if !read && self.around.micros > begun + LATE.as_micros() + TURNS {
                self.problems
                    .push("a management frame waits longer than data for the network");
            }
        }
        if self.around.port.ring_len() > 0 {
            self.problems.push("the ring is not read any more");
        }
        if self.engine.rx_held() != (0, 0) {
            self.problems.push("a frame waits for good");
        }
        if self.around.told.frames.len() != self.management {
            self.problems.push("a management frame was not read");
        }
        self.check();
    }

    fn key(&mut self) -> String {
        std::format!(
            "{:?}|{:?}|{:?}|{:?}|{}|{}|{:?}|{}|{}",
            self.left,
            self.owed,
            self.arrived,
            self.went,
            self.around.net.lent.len(),
            self.around.net.copy_room,
            self.engine.rx_held(),
            self.engine.key(),
            self.around.port.state_key(),
        )
    }
}

struct Visit {
    reached: Vec<Fact>,
    problems: Vec<&'static str>,
    moves: Vec<Move>,
    key: String,
}

fn replay<const P: usize>(path: &[Move], left: Left) -> Visit {
    crate::model::running_on::<StationModel, P, _>(|run| {
        let mut slot = Ground::new();
        let mut world = World::<P>::new(run, &mut slot, left);
        for (index, action) in path.iter().enumerate() {
            if index + 1 == path.len() {
                world.problems.clear();
            }
            world.apply(*action);
        }
        let (moves, key) = (world.moves(), world.key());
        world.ends();
        Visit {
            reached: core::mem::take(&mut world.reached),
            problems: core::mem::take(&mut world.problems),
            moves,
            key,
        }
    })
}

/// Search, and hold that nothing was wrong and that each fact was reached.
fn run<const P: usize>(left: Left, reach: Reach, ceiling: usize, must: &[Fact]) {
    let mut seen = super::search_both::Seen::default();
    let mut ahead = std::collections::VecDeque::from([Vec::new()]);
    let (mut states, mut ways, mut depth) = (0_usize, 0_usize, 0_usize);
    let mut reached: Vec<Fact> = Vec::new();
    let mut problems: Vec<(&'static str, String)> = Vec::new();
    while let Some(path) = ahead.pop_front() {
        let visit = replay::<P>(&path, left);
        ways += 1;
        depth = depth.max(path.len());
        for fact in visit.reached {
            if !reached.contains(&fact) {
                reached.push(fact);
            }
        }
        for problem in visit.problems {
            if !problems.iter().any(|(told, _)| *told == problem) {
                problems.push((problem, std::format!("{path:?}")));
            }
        }
        if !seen.insert(&visit.key) {
            continue;
        }
        states += 1;
        assert!(
            states <= ceiling,
            "{states} states over a ceiling of {ceiling}"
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
    std::println!(
        "four windows, {P} places, {left:?}, {reach:?}: {states} states, {ways} ways, depth {depth}, reached {reached:?}"
    );
    assert!(problems.is_empty(), "{problems:#?}");
    let missing: Vec<&Fact> = must.iter().filter(|fact| !reached.contains(fact)).collect();
    assert!(missing.is_empty(), "the search did not reach {missing:?}");
}

const LEFT: Left = Left {
    data: 6,
    management: 1,
    returns: 1,
    copies: 1,
    gaps: 1,
};

const ALL: [Fact; 6] = [
    Fact::HolesInManyWindows,
    Fact::OneOfTheHolesGaveWay,
    Fact::ItsFrameCameLate,
    Fact::OneOfTheHolesWasFilled,
    Fact::ManagementPassed,
    Fact::ReleasedByTheGap,
];

/// A window of three for each of four TIDs, and its places. The short run has every order of the first 5 moves.
#[test]
fn every_order_with_holes_in_four_windows_goes_on() {
    run::<PLACES>(LEFT, Reach::Moves(5), 40_000, &ALL);
}

#[test]
#[ignore = "the full run"]
fn every_order_with_holes_in_four_windows_whole() {
    run::<PLACES>(
        Left {
            data: 5,
            copies: 0,
            ..LEFT
        },
        Reach::Whole,
        2_000_000,
        &ALL,
    );
}
