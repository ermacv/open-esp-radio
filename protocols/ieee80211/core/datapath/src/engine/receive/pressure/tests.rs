//! The pressure rule's own search: every order of what the rule is told
//! (rounds, newcomers from the ring, frames the reorder retains and lets
//! go, the network's returns and copy room, the clock, the controller's
//! hold, the stop of one interface's data or of all), over cloned states of the core, a number for a
//! unit's handle.
//!
//! The world keeps its own record, apart from the core's: where each unit
//! is (waiting with its moment, retained by the reorder, held by the
//! network, gone and how), the network's room, the link, the order units
//! were offered in. The properties are the model's
//! (`design/engine-model-rx.py`), by its numbers, as far as they are the
//! rule's; the round's (P2, P4, P5, P10–P12) stay with the engine's search.
//! The world's count of what the network holds is checked against the
//! core's after every step. States merge by their whole key;
//! the waiting units' moments enter it as their age at the world's clock,
//! which is what the rule reads.

use super::*;
use core::cell::Cell;
use std::collections::BTreeSet;
use std::collections::HashSet;
use std::format;
use std::string::String;
use std::vec::Vec;

/// How long a unit may wait, in the search's microseconds.
const LATE: Duration = Duration::from_micros(2);

/// A slot for each number the search gives a unit or an MSDU.
const SLOTS: usize = 8;

impl Slotted<SLOTS> for u8 {
    fn slot(&self) -> Index<SLOTS> {
        Index::new(usize::from(*self)).expect("the search numbers no more")
    }
}

/// What a unit that arrives needs, in the order units arrive: a loan, an
/// A-MSDU of two, two loans, one that does not decapsulate, a copy, a
/// loan, a loan.
const ARRIVALS: [Need<'static, (), ()>; SLOTS] = [
    Need::Lendable((), &()),
    Need::Copies(&[(), ()]),
    Need::Lendable((), &()),
    Need::Lendable((), &()),
    Need::Unread(RxRefusal::Undecapsulable),
    Need::Copies(&[()]),
    Need::Lendable((), &()),
    Need::Lendable((), &()),
];

/// What the search may still do.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct Bounds {
    /// Units that arrive, of [`ARRIVALS`].
    units: usize,
    /// Units the reorder may retain (each let go later, in its order).
    retains: usize,
    /// Lent units the network gives back.
    returns: usize,
    /// Copies the network consumes, each giving its room back.
    frees: usize,
    /// Microseconds the clock may move by one (the head's bound is a move
    /// of its own).
    ticks: usize,
    /// Holds of the link (each may be released).
    holds: usize,
    /// Stops of all the data.
    stops: usize,
    /// Stops of one interface's data, the other's flowing on.
    halves: usize,
}

/// Where a unit went, by the world's record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gone {
    Copied,
    /// Lent, and given back by the network.
    Returned,
    Refused(RxRefusal),
    Back,
}

/// Whether any interface's data flows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Data {
    Flows,
    Stopped,
}

/// Whose data stops.
#[derive(Clone, Copy, Debug)]
enum Stops {
    /// The interface's whose units have the odd numbers: the other's stay.
    Odd,
    All,
}

impl Stops {
    const fn has(self, unit: u8) -> bool {
        match self {
            Self::Odd => unit % 2 == 1,
            Self::All => true,
        }
    }
}

/// The world: the core and its own record.
#[derive(Clone, Debug)]
struct World {
    core: Pressure<u8, u8, SLOTS, SLOTS>,
    staging: usize,
    loans: u8,
    now: Instant,
    /// The units that wait, oldest first, each with its moment.
    waits: Vec<(u8, Instant)>,
    /// Those of the arrived that hold no place: MSDUs put together from
    /// fragments.
    aside: BTreeSet<u8>,
    /// The reorder's, in their order.
    retained: Vec<u8>,
    /// The units the network holds.
    lent: BTreeSet<u8>,
    /// Units the network gave back since the last round.
    returned: usize,
    /// What the network may copy.
    copy: u8,
    link: Link,
    data: Data,
    gone: Vec<(u8, Gone)>,
    /// The units offered to the core, in the order of the reorder (the
    /// order data must keep).
    offered: Vec<u8>,
    /// The place in `offered` of the last unit delivered.
    delivered: Option<usize>,
    arrived: usize,
    left: Bounds,
    /// What the search reached, for its coverage (not in the key).
    reached: Reached,
}

/// The cases the search must reach.
#[derive(Clone, Copy, Debug, Default)]
struct Reached {
    /// Offers of a unit that does not decapsulate while one waits.
    unread_behind: usize,
    /// Offers of a unit that does not decapsulate at the last place.
    unread_at_last: usize,
}

/// One step of a path.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// A round: the head first, then what the ring and the reorder give.
    Round(Then),
    Return(u8),
    Free,
    Tick,
    Bound,
    Hold,
    Release,
    Stop(Stops),
}

/// What a round is given after the head.
#[derive(Clone, Copy, Debug)]
enum Then {
    Nothing,
    /// The next unit from the ring, offered as a newcomer.
    Newcomer,
    /// The next unit from the ring, retained by the reorder; in the last
    /// place, what waited before it is let go, and it behind them.
    Retained,
    /// The next unit from the ring, the frame that closes the hole: let go,
    /// and every retained one behind it.
    Closes,
    /// The next one, which is copied, whole from its fragments: it holds no
    /// place.
    Msdu,
}

/// What the world found wrong.
type Problems = Vec<&'static str>;

impl World {
    fn new(staging: usize, loans: u8, left: Bounds) -> Self {
        Self {
            core: Pressure::new(LATE),
            staging,
            loans,
            now: Instant::from_micros(1_000),
            waits: Vec::new(),
            aside: BTreeSet::new(),
            retained: Vec::new(),
            lent: BTreeSet::new(),
            returned: 0,
            copy: 1,
            link: Link::Carrying,
            data: Data::Flows,
            gone: Vec::new(),
            offered: Vec::new(),
            delivered: None,
            arrived: 0,
            left,
            reached: Reached::default(),
        }
    }

    fn need(unit: u8) -> Need<'static, (), ()> {
        ARRIVALS
            .get(usize::from(unit))
            .copied()
            .unwrap_or(Need::Lendable((), &()))
    }

    /// What the world's `unit` needs: an MSDU aside is one frame to copy.
    fn needs(&self, unit: u8) -> Need<'static, (), ()> {
        if self.aside.contains(&unit) {
            Need::Copies(&[()])
        } else {
            Self::need(unit)
        }
    }

    fn places_taken(&self) -> usize {
        let waits = self.waits.iter();
        self.retained.len()
            + self.lent.len()
            + waits.filter(|(unit, _)| !self.aside.contains(unit)).count()
    }

    fn steps(&self) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.data == Data::Stopped {
            return steps;
        }
        steps.push(Step::Round(Then::Nothing));
        if self.arrived < self.left.units {
            steps.push(Step::Round(Then::Newcomer));
            let next = u8::try_from(self.arrived).unwrap_or(u8::MAX);
            if matches!(Self::need(next), Need::Copies(_)) {
                steps.push(Step::Round(Then::Msdu));
            }
            if self.left.retains > 0 && self.link == Link::Carrying {
                steps.push(Step::Round(Then::Retained));
            }
            if !self.retained.is_empty() {
                steps.push(Step::Round(Then::Closes));
            }
        }
        if self.left.returns > 0 {
            steps.extend(self.lent.iter().map(|unit| Step::Return(*unit)));
        }
        if self.left.frees > 0 {
            steps.push(Step::Free);
        }
        if self.left.ticks > 0 {
            steps.push(Step::Tick);
        }
        if self.core.bound().is_some_and(|bound| bound > self.now) {
            steps.push(Step::Bound);
        }
        match self.link {
            Link::Carrying if self.left.holds > 0 => steps.push(Step::Hold),
            Link::Held => steps.push(Step::Release),
            Link::Carrying => {}
        }
        if self.left.stops > 0 {
            steps.push(Step::Stop(Stops::All));
        }
        if self.left.halves > 0 {
            steps.push(Step::Stop(Stops::Odd));
        }
        steps
    }

    fn apply(&mut self, step: Step, problems: &mut Problems) {
        match step {
            Step::Round(then) => self.round(then, problems),
            Step::Return(unit) => {
                self.left.returns -= 1;
                self.lent.remove(&unit);
                self.gone.push((unit, Gone::Returned));
                self.returned += 1;
            }
            Step::Free => {
                self.left.frees -= 1;
                self.copy = self.copy.saturating_add(1);
            }
            Step::Tick => {
                self.left.ticks -= 1;
                self.now = self.now.saturating_add(Duration::from_micros(1));
            }
            Step::Bound => {
                if let Some(bound) = self.core.bound() {
                    self.now = bound;
                }
            }
            Step::Hold => {
                self.left.holds -= 1;
                self.link = Link::Held;
            }
            Step::Release => self.link = Link::Carrying,
            Step::Stop(stops) => {
                match stops {
                    Stops::All => {
                        self.left.stops -= 1;
                        self.data = Data::Stopped;
                    }
                    Stops::Odd => self.left.halves -= 1,
                }
                self.stop(stops, problems);
            }
        }
    }

    /// The data of `stops` ends: the reorder's units of it and what waits of it go back,
    /// from wherever they stand; the others stay in their order.
    fn stop(&mut self, stops: Stops, problems: &mut Problems) {
        self.core.reclaimed(core::mem::take(&mut self.returned));
        self.retained.retain(|unit| {
            let goes = stops.has(*unit);
            if goes {
                self.gone.push((*unit, Gone::Back));
            }
            !goes
        });
        while let Some(back) = self
            .core
            .withdraw(|unit| stops.has(*unit), |aside| stops.has(*aside))
        {
            let (unit, aside) = match back {
                Kind::Unit(unit) => (unit, false),
                Kind::Aside(aside) => (aside, true),
            };
            let Some(at) = self.waits.iter().position(|(waits, _)| *waits == unit) else {
                problems.push("P13 the stop gave back a unit that does not wait");
                return;
            };
            if !stops.has(unit) || aside != self.aside.contains(&unit) {
                problems.push("P13 the stop gave back a unit that was not its own");
            }
            self.waits.remove(at);
            self.gone.push((unit, Gone::Back));
        }
        if self.waits.iter().any(|(unit, _)| stops.has(*unit)) {
            problems.push("P13 the data stopped with units waiting for the network");
        }
    }

    /// A round: the returns told, the head drained, then what the round is
    /// given, each decision carried out and checked.
    fn round(&mut self, then: Then, problems: &mut Problems) {
        self.core.reclaimed(core::mem::take(&mut self.returned));
        let lend = self
            .loans
            .saturating_sub(u8::try_from(self.lent.len()).unwrap_or(u8::MAX));
        let mut room = Room::new(lend, self.copy);
        loop {
            // The head the core reads, and whether as a unit or an MSDU aside.
            let read = Cell::new(None);
            let decision = self.core.next(
                |unit| {
                    read.set(Some((*unit, false)));
                    (Self::need(*unit), self.link)
                },
                |aside| {
                    read.set(Some((*aside, true)));
                    self.link
                },
                self.now,
                &mut room,
            );
            let head = self.waits.first().map(|(unit, _)| *unit);
            if read.get() != head.map(|head| (head, self.aside.contains(&head))) {
                problems
                    .push("P1 the core read another head than the world's, or of the other kind");
            }
            let Some((head, _)) = read.get() else {
                break;
            };
            if matches!(decision, Decision::Kept) {
                break;
            }
            self.carried(head, decision, Origin::Head, problems);
        }
        match then {
            Then::Nothing => {}
            Then::Newcomer => {
                let unit = self.arrive();
                self.offer(unit, &mut room, problems);
            }
            Then::Retained => {
                let unit = self.arrive();
                self.left.retains -= 1;
                let places = Places {
                    outside: self.retained.len(),
                    staging: self.staging,
                };
                let place = self.core.place(places);
                self.retained.push(unit);
                if place == Place::Last {
                    self.let_go(&mut room, problems);
                }
            }
            Then::Closes => {
                let unit = self.arrive();
                self.retained.insert(0, unit);
                self.let_go(&mut room, problems);
            }
            Then::Msdu => {
                let unit = self.arrive();
                self.aside.insert(unit);
                let decision = self.core.offer_aside(unit, self.link, self.now, &mut room);
                self.carried(unit, decision, Origin::Aside, problems);
            }
        }
        self.copy = room.copy;
        self.closed(room, problems);
    }

    /// The reorder lets go of all it retained, in its order, each offered
    /// from the place it is in.
    fn let_go(&mut self, room: &mut Room, problems: &mut Problems) {
        while !self.retained.is_empty() {
            let unit = self.retained.remove(0);
            self.offer(unit, room, problems);
        }
    }

    fn arrive(&mut self) -> u8 {
        let unit = u8::try_from(self.arrived).unwrap_or(u8::MAX);
        self.arrived += 1;
        unit
    }

    fn offer(&mut self, unit: u8, room: &mut Room, problems: &mut Problems) {
        let outside = self.retained.len();
        let last = self.places_taken() + 1 >= self.staging;
        if let Need::Unread(_) = Self::need(unit) {
            self.reached.unread_behind += usize::from(!self.waits.is_empty());
            self.reached.unread_at_last += usize::from(last);
        }
        let places = Places {
            outside,
            staging: self.staging,
        };
        let decision = self
            .core
            .offer(unit, (Self::need(unit), self.link), places, self.now, room);
        self.carried(unit, decision, Origin::Place { last }, problems);
    }

    /// A decision about `unit`, carried out on the world's record, and the
    /// properties of a single decision checked.
    fn carried(
        &mut self,
        unit: u8,
        decision: Decision<'_, u8, u8, (), ()>,
        origin: Origin,
        problems: &mut Problems,
    ) {
        let head = matches!(origin, Origin::Head);
        let moment = if head && self.waits.first().map(|(first, _)| *first) == Some(unit) {
            Some(self.waits.remove(0).1)
        } else if head {
            problems.push("P1 the core's head is not the world's oldest waiting unit");
            None
        } else {
            None
        };
        let handle = match &decision {
            Decision::Lend(unit, (), (), _)
            | Decision::Copy(unit, _)
            | Decision::Refused(Kind::Unit(unit), _) => Some((*unit, false)),
            Decision::CopyAside(aside, _) | Decision::Refused(Kind::Aside(aside), _) => {
                Some((*aside, true))
            }
            Decision::Kept => None,
        };
        if handle.is_some_and(|handle| handle != (unit, self.aside.contains(&unit))) {
            problems.push("P1 the core gave back another unit than it decided");
        }
        if !head {
            self.offered.push(unit);
        }
        if let Need::Unread(own) = Self::need(unit)
            && !matches!(decision, Decision::Refused(_, reason) if reason == own)
        {
            problems.push(
                "P7 a unit that does not decapsulate was not refused at once for its own reason",
            );
        }
        let delivered = matches!(
            decision,
            Decision::Lend(..) | Decision::Copy(..) | Decision::CopyAside(..)
        );
        if delivered && self.link == Link::Held {
            problems.push("P9 data was delivered while the link is held");
        }
        if delivered {
            let rank = self.offered.iter().position(|offered| *offered == unit);
            if rank < self.delivered {
                problems.push("P3 data left out of its order");
            }
            self.delivered = rank;
        }
        if !head && delivered && !self.waits.is_empty() {
            problems.push("P3 a unit was delivered past one that waits");
        }
        match decision {
            Decision::Lend(unit, (), (), _) => {
                if let Origin::Place { last: true } = origin {
                    problems.push("P6 a unit was lent at the last place");
                }
                self.lent.insert(unit);
            }
            Decision::CopyAside(aside, _) => self.gone.push((aside, Gone::Copied)),
            Decision::Copy(unit, copies) => {
                let frames = match Self::need(unit) {
                    Need::Lendable((), ()) => 1,
                    Need::Copies(frames) => frames.len(),
                    Need::Unread(_) => {
                        problems.push("P7 a unit that does not decapsulate was copied");
                        0
                    }
                };
                if copies.each().count() != frames {
                    problems.push("P1 a unit was copied with other than its frames' permits");
                }
                self.gone.push((unit, Gone::Copied));
            }
            Decision::Refused(Kind::Unit(unit) | Kind::Aside(unit), reason) => {
                match reason {
                    RxRefusal::NoPlaceToWait if !matches!(origin, Origin::Place { last: true }) => {
                        problems
                            .push("P7 a unit was refused for no place to wait with places free");
                    }
                    RxRefusal::Late
                        if !moment.is_some_and(|since| {
                            self.now
                                .checked_duration_since(since)
                                .is_some_and(|waited| waited >= LATE)
                        }) =>
                    {
                        problems.push(
                            "P7 a unit was refused late before it waited LATE from its own moment",
                        );
                    }
                    RxRefusal::LinkHeld if self.link == Link::Carrying => {
                        problems.push("P7 a unit was refused for a hold that was not");
                    }
                    RxRefusal::Undecapsulable
                        if Self::need(unit) != Need::Unread(RxRefusal::Undecapsulable) =>
                    {
                        problems.push("P7 a unit was refused for bytes it does not have");
                    }
                    RxRefusal::OutsideTheUnit
                    | RxRefusal::NoLink
                    | RxRefusal::Unverified
                    | RxRefusal::AmsduTooLong
                    | RxRefusal::Fragment
                    | RxRefusal::Reorder => {
                        problems.push("P7 a refusal without its reason");
                    }
                    _ => {}
                }
                self.gone.push((unit, Gone::Refused(reason)));
            }
            Decision::Kept => {
                if head {
                    problems.push("P1 the drain ended on a head it took");
                }
                if let Origin::Place { last: true } = origin {
                    problems.push("P6 a unit waits at the last place");
                }
                self.waits.push((unit, self.now));
            }
        }
    }

    /// The properties of a round's close, and of every state.
    fn closed(&self, room: Room, problems: &mut Problems) {
        if self.places_taken() >= self.staging {
            problems.push("P6 a round closed with no place free");
        }
        if self.waits.iter().any(|(_, since)| {
            self.now
                .checked_duration_since(*since)
                .is_some_and(|waited| waited >= LATE)
        }) {
            problems.push("P8 a unit that waited LATE from its own moment still waits");
        }
        if let Some((head, _)) = self.waits.first() {
            let can = match self.needs(*head) {
                Need::Lendable((), ()) => room.lend > 0 || room.copy > 0,
                Need::Copies(frames) => usize::from(room.copy) >= frames.len(),
                Need::Unread(_) => true,
            };
            if can && self.link == Link::Carrying {
                problems.push("P14 a unit waits for a network with room to lend or to copy");
            }
        }
    }

    /// The properties of every state, the world's record against the core.
    fn check(&self, problems: &mut Problems) {
        let mut seen: Vec<u8> = self
            .waits
            .iter()
            .map(|(unit, _)| *unit)
            .chain(self.retained.iter().copied())
            .chain(self.lent.iter().copied())
            .chain(self.gone.iter().map(|(unit, _)| *unit))
            .collect();
        seen.sort_unstable();
        if seen != (0..u8::try_from(self.arrived).unwrap_or(u8::MAX)).collect::<Vec<_>>() {
            problems.push("P1 a unit is in two places or in none");
        }
        if !self
            .core
            .queue()
            .into_iter()
            .map(|(Kind::Unit(unit) | Kind::Aside(unit), since)| (*unit, since))
            .eq(self.waits.iter().copied())
        {
            problems.push("P1 the core's waiting units are not the world's");
        }
        // The lent count is the core's, and the world's own.
        if usize::from(self.core.lent()) != self.lent.len() + self.returned {
            problems.push("P1 the core's count of lent units is not the world's");
        }
        if self.lent.len() > usize::from(self.loans) {
            problems.push("P1 the network holds more than its limit");
        }
        if self.waits.windows(2).any(|pair| pair[0].1 > pair[1].1) {
            problems.push("P3 the waiting queue is out of the order of its moments");
        }
        let bound = self
            .waits
            .first()
            .and_then(|(_, since)| since.checked_add(LATE));
        if self.core.bound() != bound {
            problems.push("P14 the head's bound is not its own");
        }
    }

    fn key(&self) -> String {
        let ages: Vec<(u8, u64)> = self
            .waits
            .iter()
            .map(|(unit, since)| {
                (
                    *unit,
                    self.now.saturating_duration_since(*since).as_micros(),
                )
            })
            .collect();
        let mut gone: Vec<String> = self.gone.iter().map(|gone| format!("{gone:?}")).collect();
        gone.sort_unstable();
        format!(
            "{ages:?}|{:?}|{}|{:?}|{:?}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}|{:?}",
            self.aside,
            self.core.lent(),
            self.retained,
            self.lent,
            self.returned,
            self.copy,
            self.link,
            self.data,
            gone,
            self.delivered,
            self.arrived,
            self.left,
        )
    }
}

/// Where a decided unit came from.
#[derive(Clone, Copy, Debug)]
enum Origin {
    Head,
    /// From no place: an MSDU whole from its fragments.
    Aside,
    /// From a place, `last` when the world finds it in the last free one.
    Place {
        last: bool,
    },
}

/// What a search found: the states it passed, or a problem and its path.
struct Found {
    states: usize,
    reached: Reached,
    problem: Option<(&'static str, Vec<Step>)>,
}

fn search(staging: usize, loans: u8, left: Bounds, ceiling: usize) -> Found {
    let mut seen = HashSet::new();
    let mut reached = Reached::default();
    let mut stack = std::vec![(World::new(staging, loans, left), Vec::new())];
    while let Some((world, path)) = stack.pop() {
        if !seen.insert(world.key()) {
            continue;
        }
        assert!(
            seen.len() <= ceiling,
            "the search passed its ceiling of {ceiling} states"
        );
        for step in world.steps() {
            let mut next = world.clone();
            next.reached = Reached::default();
            let mut problems = Problems::new();
            next.apply(step, &mut problems);
            next.check(&mut problems);
            reached.unread_behind += next.reached.unread_behind;
            reached.unread_at_last += next.reached.unread_at_last;
            let mut path = path.clone();
            path.push(step);
            if let Some(problem) = problems.first() {
                return Found {
                    states: seen.len(),
                    reached,
                    problem: Some((problem, path)),
                };
            }
            stack.push((next, path));
        }
    }
    Found {
        states: seen.len(),
        reached,
        problem: None,
    }
}

fn run(name: &str, staging: usize, loans: u8, left: Bounds, ceiling: usize) {
    let found = search(staging, loans, left, ceiling);
    std::eprintln!("pressure search {name}: {} states", found.states);
    if let Some((problem, path)) = found.problem {
        panic!("PROBLEM {problem}\n    by {path:?}");
    }
    assert!(
        found.reached.unread_behind > 0 && found.reached.unread_at_last > 0,
        "the search did not reach a unit that does not decapsulate behind a waiting one and at the last place: {:?}",
        found.reached
    );
}

/// The model's numbers: four places, one loan.
const STAGING: usize = 4;
const LOANS: u8 = 1;

#[test]
fn every_order_the_rule_is_told_keeps_its_properties() {
    run(
        "model",
        STAGING,
        LOANS,
        Bounds {
            units: 6,
            retains: 2,
            returns: 2,
            frees: 2,
            ticks: 2,
            holds: 1,
            stops: 1,
            halves: 0,
        },
        2_000_000,
    );
}

/// One interface's data stops: what waits of it goes back wherever it stands, what waits of
/// the other goes on in its order.
#[test]
fn every_order_with_one_interfaces_stop_keeps_its_properties() {
    run(
        "one interface's stop",
        STAGING,
        LOANS,
        Bounds {
            units: 6,
            retains: 1,
            returns: 1,
            frees: 1,
            ticks: 1,
            holds: 0,
            stops: 0,
            halves: 1,
        },
        2_000_000,
    );
}

#[test]
fn every_order_with_two_loans_keeps_its_properties() {
    run(
        "two loans",
        STAGING,
        2,
        Bounds {
            units: 6,
            retains: 2,
            returns: 2,
            frees: 1,
            ticks: 2,
            holds: 1,
            stops: 1,
            halves: 0,
        },
        2_000_000,
    );
}

/// The world at the last place: one lent and two retained leave one place
/// of four.
fn at_the_last_place(copy: u8) -> World {
    let mut world = World::new(
        STAGING,
        LOANS,
        Bounds {
            units: 4,
            retains: 2,
            returns: 0,
            frees: 0,
            ticks: 0,
            holds: 0,
            stops: 0,
            halves: 0,
        },
    );
    let mut problems = Problems::new();
    for step in [
        Step::Round(Then::Newcomer),
        Step::Round(Then::Retained),
        Step::Round(Then::Retained),
    ] {
        world.apply(step, &mut problems);
        world.check(&mut problems);
    }
    assert_eq!(problems, Problems::new());
    assert_eq!(world.places_taken(), STAGING - 1);
    world.copy = copy;
    world
}

/// What waits aside holds no place: with one of two places taken by nobody, a unit
/// behind it waits, and does not find itself at the last place.
#[test]
fn what_waits_aside_leaves_its_places_to_units() {
    let mut core = Pressure::<u8, u8, SLOTS, SLOTS>::new(LATE);
    let mut room = Room::new(0, 0);
    let now = Instant::from_micros(1);
    let kept = core.offer_aside::<(), ()>(0, Link::Carrying, now, &mut room);
    assert!(matches!(kept, Decision::Kept));
    let places = Places {
        outside: 0,
        staging: 2,
    };
    assert_eq!(core.place(places), Place::Held);
    let unit = (Need::Lendable((), &()), Link::Carrying);
    let kept = core.offer(1, unit, places, now, &mut room);
    assert!(matches!(kept, Decision::Kept));
    // The unit holds one: the next would be in the last.
    assert_eq!(core.place(places), Place::Last);
}

/// One of each kind waits: the bound is the moment of the one that began first,
/// whichever kind it is, and at it that one alone is late.
#[test]
fn the_bound_is_that_of_the_first_to_wait_of_either_kind() {
    for aside_first in [false, true] {
        let mut core = Pressure::<u8, u8, SLOTS, SLOTS>::new(LATE);
        let mut room = Room::new(0, 0);
        let places = Places {
            outside: 0,
            staging: 4,
        };
        let since = |turn: u64| Instant::from_micros(1 + turn);
        for turn in 0..2 {
            let kept = if (turn == 0) == aside_first {
                core.offer_aside::<(), ()>(0, Link::Carrying, since(turn), &mut room)
            } else {
                let unit = (Need::Lendable((), &()), Link::Carrying);
                core.offer(1, unit, places, since(turn), &mut room)
            };
            assert!(matches!(kept, Decision::Kept));
        }
        for turn in 0..2 {
            let bound = since(turn).checked_add(LATE);
            assert_eq!(core.bound(), bound);
            let mut next = |now| {
                core.next(
                    |_| (Need::Lendable((), &()), Link::Carrying),
                    |_| Link::Carrying,
                    now,
                    &mut room,
                )
            };
            let late = next(bound.unwrap());
            let aside = (turn == 0) == aside_first;
            assert!(match late {
                Decision::Refused(Kind::Aside(0), RxRefusal::Late) => aside,
                Decision::Refused(Kind::Unit(1), RxRefusal::Late) => !aside,
                _ => false,
            });
            assert!(matches!(next(bound.unwrap()), Decision::Kept));
        }
        assert_eq!(core.bound(), None);
    }
}

/// A copy of several frames spends room for each, or none at all.
#[test]
fn a_copy_spends_the_room_of_each_of_its_frames() {
    let mut room = Room::new(0, 3);
    let copies = room.copies(&[7, 8]).expect("room for three");
    let frames: Vec<u8> = copies.each().map(|(frame, _permit)| *frame).collect();
    assert_eq!(frames, [7, 8]);
    assert!(room.copies(&[7, 8]).is_none(), "one is left");
    assert!(room.copy().is_some());
    assert!(room.copy().is_none());
}

/// The search reaches the last place: a newcomer that could be lent is
/// copied there, and with no copy room refused for no place to wait.
#[test]
fn the_search_reaches_the_last_place() {
    for (copy, gone) in [
        (1, Gone::Copied),
        (0, Gone::Refused(RxRefusal::NoPlaceToWait)),
    ] {
        let mut world = at_the_last_place(copy);
        let mut problems = Problems::new();
        world.apply(Step::Round(Then::Newcomer), &mut problems);
        world.check(&mut problems);
        assert_eq!(problems, Problems::new());
        assert_eq!(world.gone.last(), Some(&(3, gone)));
        assert_eq!(world.places_taken(), STAGING - 1);
    }
}
