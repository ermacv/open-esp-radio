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
use oer_protocols_ieee80211_wire::data::MsduParts;
use std::collections::HashSet;
use std::collections::{BTreeMap, BTreeSet};
use std::format;
use std::string::String;
use std::vec::Vec;

/// What a network has for one unit, by numbers, and which it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Has<W> {
    lend: u8,
    copy: u8,
    of: W,
}

impl<W> Has<W> {
    const fn new(lend: u8, copy: u8, of: W) -> Self {
        Self { lend, copy, of }
    }

    fn up_to(self, most: NonZeroU16) -> Copies<W> {
        Copies(most.get().min(self.copy.into()), self.of)
    }
}

/// So many places of the network of this one.
#[derive(Debug)]
struct Copies<W>(u16, W);

impl<W> CopiesFrames for Copies<W> {
    fn count(&self) -> u16 {
        self.0
    }

    fn copy(&mut self, _: MsduParts<'_>) {
        unreachable!("the rule copies nothing itself");
    }
}

impl<W> Takes for Has<W> {
    type Cell = ();
    type Places = Copies<W>;

    fn room(&self) -> Room {
        match (self.lend, self.copy) {
            (0, 0) => Room::NoneYet,
            _ => Room::Some,
        }
    }

    fn give(self, first: First, most: NonZeroU16) -> Gives<(), Copies<W>> {
        match (first, self.lend, self.copy) {
            (_, 0, 0) => Gives::NoneYet,
            (First::Cell, 1.., _) | (First::Places, _, 0) => Gives::Cell(()),
            (First::Cell, 0, _) | (First::Places, _, _) => Gives::Places(self.up_to(most)),
        }
    }

    fn places(self, most: NonZeroU16) -> GivesPlaces<Copies<W>> {
        match self.copy {
            0 => GivesPlaces::NoneYet,
            _ => GivesPlaces::Places(self.up_to(most)),
        }
    }
}

/// How long a unit may wait, in the search's microseconds.
const LATE: Duration = Duration::from_micros(2);

/// A slot for each number the search gives a unit or an MSDU.
const SLOTS: usize = 8;

impl Slotted<SLOTS> for u8 {
    fn slot(&self) -> Index<SLOTS> {
        Index::new(usize::from(*self)).expect("the search numbers no more")
    }
}

/// One of them that the network may be lent.
pub(in crate::engine::receive) struct Lent(u8);

impl From<Lent> for u8 {
    fn from(Lent(unit): Lent) -> Self {
        unit
    }
}

impl Unit<SLOTS> for u8 {
    type Lendable = Lent;

    fn lendable(self) -> Result<Lent, Self> {
        if self == LAST {
            Err(self)
        } else {
            Ok(Lent(self))
        }
    }

    fn lies(&self) -> Lies {
        if *self == LAST {
            Lies::InTheLast
        } else {
            Lies::InItsOwn
        }
    }
}

/// What a unit that arrives needs, in the order units arrive: a loan, an
/// A-MSDU of two, two loans, one that does not decapsulate, an A-MSDU of three that the network is
/// not lent ([`LAST`]), a loan, a loan.
const ARRIVALS: [Need<()>; SLOTS] = [
    Need::Data((), 1),
    Need::Data((), 2),
    Need::Data((), 1),
    Need::Data((), 1),
    Need::Unread(RxRefusal::Undecapsulable),
    Need::Data((), 3),
    Need::Data((), 1),
    Need::Data((), 1),
];

/// The unit that the network is not lent.
const LAST: u8 = 5;

/// What the search may still do.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct Bounds {
    /// Units that arrive, of [`ARRIVALS`].
    units: usize,
    /// Units the reorder may retain (each let go later, in its order).
    retains: usize,
    /// Lent units the network gives back.
    returns: usize,
    /// Copies the networks consume, each giving its room back.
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
    /// Rounds behind which the port's ring stands for a long place.
    stands: usize,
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

/// Whether the units are of one interface or of two.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lines {
    One,
    /// The access point's have the odd numbers.
    ByNumber,
}

/// The place of a line's room in the world's record.
const fn copies_of(line: VifRole) -> usize {
    match line {
        VifRole::Station => 0,
        VifRole::AccessPoint => 1,
    }
}

/// Whether any interface's data flows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Data {
    Flows,
    Stopped,
}

/// Whether the link carries its data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Goes {
    Carrying,
    Held,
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
    /// How many MSDUs the network has of a unit that was begun, and those that nobody got of one.
    begun: BTreeMap<u8, u16>,
    lost: u16,
    /// Those of a unit that gave its long place.
    gave_way: u16,
    /// Those of the arrived that hold no place: MSDUs put together from
    /// fragments.
    aside: BTreeSet<u8>,
    /// The reorder's, in their order.
    retained: Vec<u8>,
    /// The units the network holds.
    lent: BTreeSet<u8>,
    /// Units the network gave back since the last round.
    returned: usize,
    /// What the network of each line may copy.
    copy: [u8; 2],
    link: Goes,
    data: Data,
    lines: Lines,
    gone: Vec<(u8, Gone)>,
    /// The units offered to the core, in the order of the reorder (the
    /// order data must keep).
    offered: Vec<u8>,
    /// The place in `offered` of the last unit delivered.
    delivered: [Option<usize>; 2],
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
    /// Units that waited with what was left of them, and went on from there to their end.
    went_on: usize,
    /// Units of which the rest was refused as they waited.
    ended_late: usize,
    /// Units that wait in the last place.
    waits_in_the_last: usize,
    /// Rounds that ended with every place lent or retained.
    nobody_frees: usize,
    /// Units that gave their long place, behind others that wait.
    gave_way: usize,
    /// Offers of a unit that does not decapsulate at the last place.
    unread_at_last: usize,
}

/// One step of a path.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// A round: the head first, then what the ring and the reorder give.
    Round(Given),
    Return(u8),
    Free(VifRole),
    Tick,
    Bound,
    Hold,
    Release,
    Stop(Stops),
}

/// What a round is given after the head.
#[derive(Clone, Copy, Debug)]
enum Given {
    Nothing,
    /// The next unit from the ring, offered as a newcomer.
    Newcomer,
    /// The next unit from the ring, retained by the reorder. Where that leaves no place that comes free by
    /// itself, all that it retains is let go in its order.
    Retained,
    /// The next unit from the ring, the frame that closes the hole: let go,
    /// and every retained one behind it.
    Closes,
    /// The next one, which is copied, whole from its fragments: it holds no
    /// place.
    Msdu,
    /// Nothing, and the port's ring stands for a long place.
    Stands,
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
            begun: BTreeMap::new(),
            lost: 0,
            gave_way: 0,
            aside: BTreeSet::new(),
            retained: Vec::new(),
            lent: BTreeSet::new(),
            returned: 0,
            copy: [1; 2],
            link: Goes::Carrying,
            data: Data::Flows,
            lines: if left.halves > 0 {
                Lines::ByNumber
            } else {
                Lines::One
            },
            gone: Vec::new(),
            offered: Vec::new(),
            delivered: [None; 2],
            arrived: 0,
            left,
            reached: Reached::default(),
        }
    }

    fn need(unit: u8) -> Need<()> {
        ARRIVALS
            .get(usize::from(unit))
            .copied()
            .unwrap_or(Need::Data((), 1))
    }

    /// What the world's `unit` needs: an MSDU aside is one frame to copy.
    fn needs(&self, unit: u8) -> Need<()> {
        if self.aside.contains(&unit) {
            Need::Data((), 1)
        } else {
            Self::need(unit)
        }
    }

    /// The line of `unit`: where one interface may stop beside the other each has its own,
    /// with a network of its own; else there is one.
    fn line(&self, unit: u8) -> VifRole {
        match self.lines {
            Lines::One => VifRole::Station,
            Lines::ByNumber if Stops::Odd.has(unit) => VifRole::AccessPoint,
            Lines::ByNumber => VifRole::Station,
        }
    }

    /// The link of what is in `line`.
    const fn goes(&self, line: VifRole) -> Link<VifRole> {
        match self.link {
            Goes::Held => Link::Held,
            Goes::Carrying => Link::Carrying(line),
        }
    }

    /// What the network of `line` has now.
    fn has(&self, line: VifRole) -> Has<VifRole> {
        let held = u8::try_from(self.lent.len()).unwrap_or(u8::MAX);
        Has::new(
            self.loans.saturating_sub(held),
            self.copy[copies_of(line)],
            line,
        )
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
        steps.push(Step::Round(Given::Nothing));
        let last = |(unit, _): &(u8, Instant)| *unit == LAST && !self.aside.contains(unit);
        if self.left.stands > 0 && self.waits.iter().any(last) {
            steps.push(Step::Round(Given::Stands));
        }
        // A unit comes out of the ring into a free place.
        if self.arrived < self.left.units && self.places_taken() < self.staging {
            steps.push(Step::Round(Given::Newcomer));
            let next = u8::try_from(self.arrived).unwrap_or(u8::MAX);
            if matches!(Self::need(next), Need::Data(_, 2..)) {
                steps.push(Step::Round(Given::Msdu));
            }
            if self.left.retains > 0 && self.link == Goes::Carrying {
                steps.push(Step::Round(Given::Retained));
            }
            if !self.retained.is_empty() {
                steps.push(Step::Round(Given::Closes));
            }
        }
        if self.left.returns > 0 {
            steps.extend(self.lent.iter().map(|unit| Step::Return(*unit)));
        }
        if self.left.frees > 0 {
            steps.push(Step::Free(VifRole::Station));
            if self.lines == Lines::ByNumber {
                steps.push(Step::Free(VifRole::AccessPoint));
            }
        }
        if self.left.ticks > 0 {
            steps.push(Step::Tick);
        }
        if self.core.bound().is_some_and(|bound| bound > self.now) {
            steps.push(Step::Bound);
        }
        match self.link {
            Goes::Carrying if self.left.holds > 0 => steps.push(Step::Hold),
            Goes::Held => steps.push(Step::Release),
            Goes::Carrying => {}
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
            Step::Free(line) => {
                self.left.frees -= 1;
                self.copy[copies_of(line)] += 1;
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
                self.link = Goes::Held;
            }
            Step::Release => self.link = Goes::Carrying,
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
        let lines = match stops {
            Stops::Odd => &[VifRole::AccessPoint][..],
            Stops::All => &[VifRole::Station, VifRole::AccessPoint],
        };
        while let Some(back) = lines.iter().find_map(|line| self.core.withdraw(*line)) {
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
    fn round(&mut self, then: Given, problems: &mut Problems) {
        self.core.reclaimed(core::mem::take(&mut self.returned));
        self.drain(problems);
        match then {
            Given::Nothing => {}
            Given::Stands => {
                self.left.stands -= 1;
                self.stands(problems);
                self.drain(problems);
            }
            Given::Newcomer => {
                let unit = self.arrive();
                self.offer(unit, problems);
            }
            Given::Retained => {
                let unit = self.arrive();
                self.left.retains -= 1;
                self.retained.push(unit);
            }
            Given::Closes => {
                let unit = self.arrive();
                self.retained.insert(0, unit);
                self.let_go(problems);
            }
            Given::Msdu => {
                let unit = self.arrive();
                self.aside.insert(unit);
                let line = self.line(unit);
                let link = (line, self.goes(line));
                let has = self.has(line);
                let decision = self.core.offer_aside(unit, link, |_| has, self.now);
                self.carried(unit, decision, Origin::Aside, problems);
            }
        }
        let units = self
            .waits
            .iter()
            .filter(|(unit, _)| !self.aside.contains(unit));
        let expected = match (self.places_taken() < self.staging, units.count()) {
            (true, _) => Frees::Free,
            (false, 0) => Frees::Nobody,
            (false, _) => Frees::Waiting,
        };
        let outside = Length::new(self.retained.len()).unwrap();
        if self.core.frees(outside, self.staging) != expected {
            problems.push("P18 the core says wrongly what frees a place");
        }
        if expected == Frees::Nobody {
            self.reached.nobody_frees += 1;
            self.let_go(problems);
        }
        self.closed(problems);
    }

    /// The heads, as far as the networks have room.
    fn drain(&mut self, problems: &mut Problems) {
        for line in [VifRole::Station, VifRole::AccessPoint] {
            loop {
                // The head the core reads, and whether as a unit or an MSDU aside.
                let read = Cell::new(None);
                let (goes, has) = (self.goes(line), self.has(line));
                let decision = self.core.next(
                    line,
                    |unit| {
                        read.set(Some((*unit, false)));
                        (Self::need(*unit), goes)
                    },
                    |aside| {
                        read.set(Some((*aside, true)));
                        goes
                    },
                    |_| has,
                    self.now,
                );
                let head = self.head(line);
                if read.get() != head.map(|head| (head, self.aside.contains(&head))) {
                    problems.push(
                        "P1 the core read another head than the world's, or of the other kind",
                    );
                }
                let Some((head, _)) = read.get() else {
                    break;
                };
                if matches!(decision, Decision::Kept) {
                    break;
                }
                self.carried(head, decision, Origin::Head, problems);
            }
        }
    }

    /// The ring stands for a long place: the unit in the last of them goes, wherever it waits, and nobody else.
    fn stands(&mut self, problems: &mut Problems) {
        for line in [VifRole::Station, VifRole::AccessPoint] {
            let at = self.waits.iter().position(|(unit, _)| {
                *unit == LAST && !self.aside.contains(unit) && self.line(*unit) == line
            });
            let all = |unit: &u8| match Self::need(*unit) {
                Need::Data((), all) => all,
                Need::Unread(_) => 1,
            };
            let decision: Decision<Lent, u8, u8, (), VifRole, (), Copies<VifRole>> =
                self.core.gives_way(line, all);
            match (at, decision) {
                (None, Decision::Kept) => {}
                (
                    Some(at),
                    Decision::Refused(Kind::Unit(LAST), RxRefusal::NoPlaceToWait, msdus),
                ) => {
                    self.waits.remove(at);
                    let begun = self.begun.get(&LAST).copied();
                    if msdus != all(&LAST) - begun.unwrap_or(0) {
                        problems.push("P16 a unit that gave way was miscounted");
                    }
                    if begun.is_some() {
                        self.lost += msdus;
                    }
                    self.gave_way += msdus;
                    self.reached.gave_way += usize::from(at != 0);
                    self.gone
                        .push((LAST, Gone::Refused(RxRefusal::NoPlaceToWait)));
                }
                _ => problems.push("P17 the last long place was not given, or another one was"),
            }
        }
    }

    /// The reorder lets go of all it retained, in its order, each offered
    /// from the place it is in.
    fn let_go(&mut self, problems: &mut Problems) {
        while !self.retained.is_empty() {
            let unit = self.retained.remove(0);
            self.offer(unit, problems);
        }
    }

    /// The oldest of `line` that waits.
    fn head(&self, line: VifRole) -> Option<u8> {
        let waits = self.waits.iter().map(|(unit, _)| *unit);
        waits.into_iter().find(|unit| self.line(*unit) == line)
    }

    fn arrive(&mut self) -> u8 {
        let unit = u8::try_from(self.arrived).unwrap_or(u8::MAX);
        self.arrived += 1;
        unit
    }

    fn offer(&mut self, unit: u8, problems: &mut Problems) {
        let outside = Length::new(self.retained.len()).unwrap();
        let last = self.places_taken() + 1 >= self.staging;
        if let Need::Unread(_) = Self::need(unit) {
            self.reached.unread_behind += usize::from(!self.waits.is_empty());
            self.reached.unread_at_last += usize::from(last);
        }
        let places = Places {
            outside,
            staging: self.staging,
        };
        let line = self.line(unit);
        let has = self.has(line);
        let asks = (Self::need(unit), self.goes(line), |_: &VifRole| has);
        let decision = self.core.offer(unit, line, asks, places, self.now);
        self.carried(unit, decision, Origin::Place { last }, problems);
    }

    /// A decision about `unit`, carried out on the world's record, and the
    /// properties of a single decision checked.
    fn carried(
        &mut self,
        unit: u8,
        decision: Decision<Lent, u8, u8, (), VifRole, (), Copies<VifRole>>,
        origin: Origin,
        problems: &mut Problems,
    ) {
        let head = matches!(origin, Origin::Head);
        let line = self.line(unit);
        let first = self
            .waits
            .iter()
            .position(|(waits, _)| Some(*waits) == self.head(line));
        let moment = if head && self.head(line) == Some(unit) {
            first.map(|first| self.waits.remove(first).1)
        } else if head {
            problems.push("P1 the core's head is not the world's oldest waiting unit");
            None
        } else {
            None
        };
        let handle = match &decision {
            Decision::Lend(Lent(unit), (), _, _)
            | Decision::Copy(unit, (), _)
            | Decision::Refused(Kind::Unit(unit), _, _) => Some((*unit, false)),
            Decision::CopyAside(aside, _) | Decision::Refused(Kind::Aside(aside), _, _) => {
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
            && !matches!(decision, Decision::Refused(_, reason, 1) if reason == own)
        {
            problems.push(
                "P7 a unit that does not decapsulate was not refused at once for its own reason",
            );
        }
        let delivered = matches!(
            decision,
            Decision::Lend(..) | Decision::Copy(..) | Decision::CopyAside(..)
        );
        if delivered && self.link == Goes::Held {
            problems.push("P9 data was delivered while the link is held");
        }
        if delivered {
            let rank = self.offered.iter().position(|offered| *offered == unit);
            if rank < self.delivered[copies_of(line)] {
                problems.push("P3 data left out of its order");
            }
            self.delivered[copies_of(line)] = rank;
        }
        if !head && delivered && self.head(line).is_some() {
            problems.push("P3 a unit was delivered past one that waits");
        }
        match decision {
            Decision::Lend(Lent(unit), (), _, to) => {
                self.told_whose(line, to, problems);
                if unit == LAST || self.begun.contains_key(&unit) {
                    problems
                        .push("P6 a unit was lent that the network is not lent, or has a part of");
                }
                if let Origin::Place { last: true } = origin
                    && self.copy[copies_of(line)] > 0
                {
                    problems.push("P6 a unit was lent at the last place that could be copied");
                }
                self.lent.insert(unit);
            }
            Decision::CopyAside(aside, Copies(_, to)) => {
                self.told_whose(line, to, problems);
                self.copy[copies_of(line)] -= 1;
                self.gone.push((aside, Gone::Copied));
            }
            Decision::Copy(unit, (), part) => {
                let Part { skip, places, then } = part;
                self.told_whose(line, places.1, problems);
                if skip != self.begun.get(&unit).copied().unwrap_or(0) {
                    problems.push("P16 a part does not begin behind the one before it");
                }
                let count = places.count();
                if count == 0 {
                    problems.push("P1 a unit was copied into no place");
                }
                self.copy[copies_of(line)] -= u8::try_from(count).unwrap();
                let went = skip + count;
                let left = match Self::need(unit) {
                    Need::Data((), all) => all.checked_sub(went),
                    Need::Unread(_) => None,
                };
                let Some(left) = left else {
                    problems.push("P7 a unit was copied past its MSDUs, or without any");
                    return;
                };
                if left > 0 && self.copy[copies_of(line)] > 0 {
                    problems.push("P14 a part ended with room for the next MSDU");
                }
                match then {
                    Then::Back => {
                        if left != 0 {
                            problems.push("P16 a unit went back with MSDUs left");
                        }
                        self.reached.went_on += usize::from(skip != 0);
                        self.gone.push((unit, Gone::Copied));
                    }
                    Then::Waits(on) => {
                        if left == 0 {
                            problems.push("P16 a unit waits with nothing left");
                        }
                        self.begun.insert(unit, went);
                        self.core.goes_on(unit, on);
                        // Where it was, from its own moment.
                        match (first, moment) {
                            (Some(first), Some(moment)) => {
                                self.waits.insert(first, (unit, moment));
                            }
                            _ => self.waits.push((unit, self.now)),
                        }
                    }
                }
            }
            Decision::Refused(Kind::Unit(unit) | Kind::Aside(unit), reason, msdus) => {
                let begun = self.begun.get(&unit).copied();
                let left = match self.needs(unit) {
                    Need::Data((), all) => all - begun.unwrap_or(0),
                    Need::Unread(_) => 1,
                };
                if msdus != left {
                    problems.push("P16 a refusal counts other than the MSDUs that are left");
                }
                if begun.is_some() {
                    self.lost += left;
                    self.reached.ended_late += usize::from(reason == RxRefusal::Late);
                }
                match reason {
                    RxRefusal::NoPlaceToWait => {
                        problems.push("P7 a unit was refused for a place that nobody asked for");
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
                    RxRefusal::LinkHeld if self.link == Goes::Carrying => {
                        problems.push("P7 a unit was refused for a hold that was not");
                    }
                    RxRefusal::Undecapsulable
                        if Self::need(unit) != Need::Unread(RxRefusal::Undecapsulable) =>
                    {
                        problems.push("P7 a unit was refused for bytes it does not have");
                    }
                    RxRefusal::NoLink
                    | RxRefusal::Unverified
                    | RxRefusal::AmsduAddresses
                    | RxRefusal::NoAgreement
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
                self.reached.waits_in_the_last +=
                    usize::from(matches!(origin, Origin::Place { last: true }));
                self.waits.push((unit, self.now));
            }
        }
    }

    /// A delivery names whom the link it was offered with is of.
    fn told_whose(&self, line: VifRole, to: VifRole, problems: &mut Problems) {
        if line != to {
            problems.push("P15 a unit went to the other interface's network");
        }
    }

    /// The properties of a round's close, and of every state.
    fn closed(&self, problems: &mut Problems) {
        let full = self.places_taken() >= self.staging;
        let waits = self
            .waits
            .iter()
            .any(|(unit, _)| !self.aside.contains(unit));
        if full && !waits && !self.retained.is_empty() {
            problems.push("P6 a round closed with no place free, a hole, and nothing that waits");
        }
        if self.waits.iter().any(|(_, since)| {
            self.now
                .checked_duration_since(*since)
                .is_some_and(|waited| waited >= LATE)
        }) {
            problems.push("P8 a unit that waited LATE from its own moment still waits");
        }
        for line in [VifRole::Station, VifRole::AccessPoint] {
            let (Some(head), Link::Carrying(_)) = (self.head(line), self.goes(line)) else {
                continue;
            };
            let room = self.has(line);
            let can = match self.needs(head) {
                Need::Data((), _) => {
                    let lendable = head != LAST
                        && !self.aside.contains(&head)
                        && !self.begun.contains_key(&head);
                    room.lend > 0 && lendable || room.copy > 0
                }
                Need::Unread(_) => true,
            };
            if can {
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
        let parts = UnitsInParts {
            begun: u16::try_from(self.begun.len()).unwrap(),
            lost: self.lost,
            gave_way: self.gave_way,
        };
        if self.core.in_parts() != parts {
            problems.push("P16 the count of units in parts is not the world's");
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
            "{ages:?}|{:?}|{}|{}|{:?}|{}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{:?}",
            self.begun,
            self.lost,
            self.gave_way,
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
            reached.went_on += next.reached.went_on;
            reached.gave_way += next.reached.gave_way;
            reached.ended_late += next.reached.ended_late;
            reached.waits_in_the_last += next.reached.waits_in_the_last;
            reached.nobody_frees += next.reached.nobody_frees;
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
        found.reached.unread_behind > 0
            && found.reached.unread_at_last > 0
            && (left.stands == 0 || found.reached.gave_way > 0)
            && found.reached.went_on > 0
            && found.reached.waits_in_the_last > 0
            && found.reached.ended_late > 0,
        "the search did not reach a unit that does not decapsulate behind a waiting one and at the last place, one in parts to its end or to its lateness, or one that waits in the last place: {:?}",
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
            stands: 0,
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
            stands: 0,
        },
        2_000_000,
    );
}

/// The ring stands for a long place: the unit in the last one goes, wherever it is in its line, and those behind
/// it go on.
#[test]
fn every_order_with_a_ring_that_stands_keeps_its_properties() {
    run(
        "the ring stands",
        STAGING,
        LOANS,
        Bounds {
            units: 7,
            retains: 1,
            returns: 1,
            frees: 2,
            ticks: 1,
            holds: 0,
            stops: 0,
            halves: 0,
            stands: 1,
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
            stands: 0,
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
            stands: 0,
        },
    );
    let mut problems = Problems::new();
    for step in [
        Step::Round(Given::Newcomer),
        Step::Round(Given::Retained),
        Step::Round(Given::Retained),
    ] {
        world.apply(step, &mut problems);
        world.check(&mut problems);
    }
    assert_eq!(problems, Problems::new());
    assert_eq!(world.places_taken(), STAGING - 1);
    world.copy = [copy; 2];
    world
}

/// What waits aside holds no place: with one of two places taken by nobody, a unit
/// behind it waits, and does not find itself at the last place.
#[test]
fn what_waits_aside_leaves_its_places_to_units() {
    let mut core = Pressure::<u8, u8, SLOTS, SLOTS>::new(LATE);
    let full = Has::new(0, 0, ());
    let line = VifRole::Station;
    let now = Instant::from_micros(1);
    let kept = core.offer_aside::<(), _, _>(0, (line, Link::Carrying(())), |()| full, now);
    assert!(matches!(kept, Decision::Kept));
    let places = Places {
        outside: Length::ZERO,
        staging: 2,
    };
    assert_eq!(core.place(places), Place::Held);
    let unit = (Need::Data((), 1), Link::Carrying(()), |_: &()| full);
    let kept = core.offer(1, line, unit, places, now);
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
        let full = Has::new(0, 0, ());
        let line = VifRole::Station;
        let places = Places {
            outside: Length::ZERO,
            staging: 4,
        };
        let since = |turn: u64| Instant::from_micros(1 + turn);
        for turn in 0..2 {
            let kept = if (turn == 0) == aside_first {
                core.offer_aside::<(), _, _>(0, (line, Link::Carrying(())), |()| full, since(turn))
            } else {
                let unit = (Need::Data((), 1), Link::Carrying(()), |_: &()| full);
                core.offer(1, line, unit, places, since(turn))
            };
            assert!(matches!(kept, Decision::Kept));
        }
        for turn in 0..2 {
            let bound = since(turn).checked_add(LATE);
            assert_eq!(core.bound(), bound);
            let link = || Link::Carrying(());
            let mut next = |now| {
                core.next(
                    line,
                    |_| (Need::Data((), 1), link()),
                    |_| link(),
                    |()| full,
                    now,
                )
            };
            let late = next(bound.unwrap());
            let aside = (turn == 0) == aside_first;
            assert!(match late {
                Decision::Refused(Kind::Aside(0), RxRefusal::Late, 1) => aside,
                Decision::Refused(Kind::Unit(1), RxRefusal::Late, 1) => !aside,
                _ => false,
            });
            assert!(matches!(next(bound.unwrap()), Decision::Kept));
        }
        assert_eq!(core.bound(), None);
    }
}

/// A client's first data is before one that waits already, once its link carries, and began to wait behind it: the bound
/// is the other's.
#[test]
fn the_first_in_an_access_points_line_is_not_the_first_to_be_over() {
    let mut core = Pressure::<u8, u8, SLOTS, SLOTS>::new(LATE);
    core.waits_for(LATE, Duration::from_micros(100));
    let places = Places {
        outside: Length::ZERO,
        staging: 4,
    };
    let (line, at) = (VifRole::AccessPoint, Instant::from_micros);
    let full = |_: &()| Has::new(0, 0, ());
    let first = (Need::Data((), 1), Link::First(1, at(1)), full);
    let second = (Need::Data((), 1), Link::Carrying(()), full);
    for (unit, need, now) in [(0, first, 1), (1, second, 2)] {
        let kept = core.offer(unit, line, need, places, at(now));
        assert!(matches!(kept, Decision::Kept));
    }
    assert_eq!(core.first_data(|_| Stands::Goes, at(3)), None);
    assert_eq!(core.units.first(line).map(|of| of.handle), Some(0));
    assert_eq!(core.bound(), at(2).checked_add(LATE));
}

/// An interface whose network takes nothing holds up nobody of the other's: each has its
/// line.
#[test]
fn a_full_network_holds_its_own_line_alone() {
    let mut core = Pressure::<u8, u8, SLOTS, SLOTS>::new(LATE);
    let now = Instant::from_micros(1);
    let places = Places {
        outside: Length::ZERO,
        staging: 4,
    };
    let unit = |line, copies| {
        let asks = move |line: &VifRole| Has::new(0, copies, *line);
        (Need::Data((), 1), Link::Carrying(line), asks)
    };
    let (station, access_point) = (VifRole::Station, VifRole::AccessPoint);
    let kept = core.offer(0, station, unit(station, 0), places, now);
    assert!(matches!(kept, Decision::Kept));
    let went = core.offer(1, access_point, unit(access_point, 1), places, now);
    assert!(matches!(
        went,
        Decision::Copy(
            1,
            (),
            Part {
                places: Copies(1, VifRole::AccessPoint),
                ..
            }
        )
    ));
}

/// A unit of six MSDUs goes in parts over a network of none, one or four places a round, from the MSDU that
/// comes next, and what is behind it waits; of one that was not over in time the rest is counted.
#[test]
fn a_unit_goes_in_parts_as_the_network_has_places() {
    for (room, rounds) in [(0, None), (1, Some(6)), (4, Some(2)), (6, Some(1))] {
        for unit in [LAST, 0] {
            let mut core = Pressure::<u8, u8, SLOTS, SLOTS>::new(LATE);
            let line = VifRole::Station;
            let now = Instant::from_micros(1);
            let places = Places {
                outside: Length::ZERO,
                staging: 4,
            };
            let link = || Link::Carrying(());
            let has = |(): &()| Has::new(0, room, ());
            let mut decision =
                core.offer(unit, line, (Need::Data((), 6), link(), has), places, now);
            let mut went = 0;
            for round in 1..=6 {
                let Decision::Copy(unit, (), part) = decision else {
                    assert!(matches!(decision, Decision::Kept) && room == 0);
                    break;
                };
                assert_eq!(part.skip, went);
                went += part.places.count();
                match part.then {
                    Then::Back => {
                        assert_eq!((went, Some(round)), (6, rounds));
                        break;
                    }
                    Then::Waits(on) => core.goes_on(unit, on),
                }
                assert_eq!(core.waiting(), 1);
                let behind = (Need::Data((), 1), link(), |_: &()| Has::new(4, 4, ()));
                assert!(matches!(
                    core.clone().offer(1, line, behind, places, now),
                    Decision::Kept
                ));
                decision = core.next(line, |_| (Need::Data((), 6), link()), |_| link(), has, now);
            }
            if room == 0 {
                let late = core.next(
                    line,
                    |_| (Need::Data((), 6), link()),
                    |_| link(),
                    has,
                    now.saturating_add(LATE),
                );
                assert!(matches!(
                    late,
                    Decision::Refused(Kind::Unit(_), RxRefusal::Late, 6)
                ));
            }
            assert_eq!(core.waiting(), 0);
        }
    }
}

/// In the last place a newcomer that could be lent is copied, and with no copy room it waits there.
#[test]
fn a_unit_in_the_last_place_is_copied_or_waits() {
    for copy in [1, 0] {
        let mut world = at_the_last_place(copy);
        let mut problems = Problems::new();
        world.apply(Step::Round(Given::Newcomer), &mut problems);
        world.check(&mut problems);
        assert_eq!(problems, Problems::new());
        if copy == 1 {
            assert_eq!(world.gone.last(), Some(&(3, Gone::Copied)));
            assert_eq!(world.places_taken(), STAGING - 1);
        } else {
            assert_eq!(world.waits, [(3, world.now)]);
            assert_eq!(world.places_taken(), STAGING);
        }
    }
}

/// A row keeps its turns whatever comes in between or leaves from between, and no row knows another's.
#[test]
fn a_row_is_in_its_turns_whoever_comes_or_goes() {
    let mut slots = Slots::<u8, SLOTS>::new();
    let waits = |handle, line, turn| Waiting {
        handle,
        line,
        since: Instant::EPOCH,
        turn,
        gone: 0,
    };
    let row = |slots: &Slots<u8, SLOTS>, line| -> Vec<u8> {
        let row = Slots::<u8, SLOTS>::row(line);
        slots.each(row).map(|at| at.get() as u8).collect()
    };
    for (handle, line, turn) in [
        (5, Line::AccessPoint, 10),
        (1, Line::Station, 11),
        (3, Line::AccessPoint, 14),
        // It began to wait before the last of them, and after the first.
        (7, Line::AccessPoint, 12),
        (2, Line::AccessPoint, 9),
        (6, Line::First(1), 1),
    ] {
        slots.put(waits(handle, line, turn));
    }
    assert_eq!(row(&slots, Line::AccessPoint), [2, 5, 7, 3]);
    assert_eq!(row(&slots, Line::Station), [1]);
    assert_eq!(slots.count(), 6);
    let taken = slots.pop_where(Line::AccessPoint, |waiting| waiting.handle == 7);
    assert_eq!(taken.map(|waiting| waiting.handle), Some(7));
    let taken = slots.pop_where(Line::AccessPoint, |waiting| waiting.handle == 3);
    assert_eq!(taken.map(|waiting| waiting.turn), Some(14));
    // Behind the new last one.
    slots.put(waits(4, Line::AccessPoint, 20));
    assert_eq!(row(&slots, Line::AccessPoint), [2, 5, 4]);
    let popped = core::iter::from_fn(|| slots.pop(VifRole::AccessPoint));
    assert_eq!(
        popped.map(|waiting| waiting.handle).collect::<Vec<_>>(),
        [2, 5, 4]
    );
    assert_eq!(
        slots
            .pop_where(Line::First(0), |_| true)
            .map(|of| of.handle),
        Some(6)
    );
    assert_eq!(slots.count(), 1, "the station's");
}
