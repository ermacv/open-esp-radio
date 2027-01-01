//! The pressure rule: what waits
//! for the network, in the order of the moment each unit began to wait.
//!
//! Two kinds wait: a unit in one of the port's staging places, by its handle `U`,
//! and what holds no place, `A` (an MSDU put together from fragments, in its
//! context). The core knows nothing of either but its own slot ([`Slotted`]). What
//! it cannot know it is told as values: what a unit needs of the network
//! ([`Need`], read by the round from the unit's bytes), whether its link is held
//! ([`Link`]) and the places the reorder
//! retains ([`Places`]). It answers with a sum that carries the handle back
//! ([`Decision`]), or keeps the handle: every call that takes a handle gives it
//! back or keeps it in its slot; the lent count changes only with a loan it
//! decides and a return it is told. The network's room is spent here: spending it
//! is the rule's decision.
//!
//! **An interface has a line of its own**, since each has its own network: the one whose
//! network takes nothing holds the other's units nowhere but in the places, which are the
//! port's. "Behind", "waits" and "the head" below are said of a line.
//!
//! - A unit is delivered when nothing waits and the network has room: lent
//!   when it may be, else copied; else it waits behind, in the order of its
//!   moment.
//! - A unit is copied an MSDU at a time, as many as the network has room for, over as many rounds as
//!   that takes: at the head of its line it waits with what is left of it ([`Part`]). How many MSDUs it
//!   has is never a reason to refuse it, and what is refused of it is counted by the MSDU.
//! - **A unit waits in the last place as in any other**, and from there on the port's ring is not read until
//!   nobody waits for a network ([`Reading`]), by its room or by `late`. What the ring has no buffer for is not
//!   acknowledged meanwhile, and its sender has it yet. A newcomer in the last place is copied where it can be, and
//!   lent only else: a loan has no time of its own.
//! - A unit that the network is not lent ([`Unit::lendable`]) waits and is copied as any other. It is one of
//!   a kind of which the port has few, so it waits for no client's link: none of the first data is one. And it
//!   waits only while nobody asks for its place: where the port's ring stands for one, what is left of it is
//!   refused ([`Pressure::gives_way`]), for everything that is received waits behind that ring, whoever's
//!   it is.
//! - A unit that does not decapsulate is refused for its reason when it is
//!   offered: it never waits and keeps no place past the round.
//! - A unit that waited `late` from its own moment is refused at the head,
//!   every late head in one round; a held link's unit is refused when it
//!   reaches the head; a stopping interface's line goes back
//!   ([`Pressure::withdraw`]).

use core::num::NonZeroU16;

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::{Index, Length};

use oer_protocols_ieee80211_contracts_lower_mac::{PLACES, VifRole};

use super::{Reading, RxRefusal, UnitsInParts};
use crate::network::{CopiesFrames, First, Gives, GivesPlaces, Room};

/// A unit in a staging place, as the rule needs to know it.
pub(super) trait Unit<const N: usize>: Slotted<N> + Sized {
    /// One that the network may be lent.
    type Lendable: Into<Self>;

    /// It, as one that the network may be lent.
    ///
    /// # Errors
    ///
    /// It, as it was: the network gets copies of it alone.
    fn lendable(self) -> Result<Self::Lendable, Self>;

    /// Whose place it lies in.
    fn lies(&self) -> Lies;
}

/// What frees a staging place when the port has none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Frees {
    /// Nothing has to: there is one.
    Free,
    /// One of those that wait for a network, by its room or by its time.
    Waiting,
    /// None of those that wait for a network: all are lent or retained, or wait for a client's link.
    Nobody,
}

/// Whether others may ask for the place of a unit that waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Lies {
    /// Nobody does: there are more.
    InItsOwn,
    /// The next of its kind does: it is the last.
    InTheLast,
}

/// What a unit needs of the network, read by the round from its bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Need<T> {
    /// Its MSDUs, which lie where `T` says, and how many they are: one loan of the unit, or a copy
    /// of each.
    Data(T, u16),
    /// Its bytes do not decapsulate: it is refused for the reason when it
    /// is offered, before the queue, its place and its link (a refusal
    /// keeps no order).
    Unread(RxRefusal),
}

/// The network that a unit goes to, asked for that unit alone.
pub(super) trait Takes {
    /// A cell for the unit.
    type Cell;
    /// Places for some of its MSDUs.
    type Places: CopiesFrames;

    fn room(&self) -> Room;
    /// The one or the other, for a unit of `most` MSDUs.
    fn give(self, first: First, most: NonZeroU16) -> Gives<Self::Cell, Self::Places>;
    /// Places alone, for `most` MSDUs.
    fn places(self, most: NonZeroU16) -> GivesPlaces<Self::Places>;
}

/// Whether a unit's link carries its data, as the controller left it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Link<W> {
    /// It does, for the peer `W`.
    Carrying(W),
    /// The controller holds it, and has the message of this peer that lets it go, since then: its
    /// first data is kept.
    First(u8, Instant),
    /// The controller holds it (or the frame is of no link of ours).
    Held,
}

/// The port's places as a round finds them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Places {
    /// Those taken outside the core: the reorder's retained.
    pub(super) outside: Length<PLACES>,
    /// All of them.
    pub(super) staging: usize,
}

/// A handle that has a slot of its own among `N` in which it may wait: no two that
/// exist at once have the same. It is moved in, so one that waits is offered by
/// nobody, and its slot is empty when it comes.
pub(super) trait Slotted<const N: usize> {
    fn slot(&self) -> Index<N>;
}

/// What one waits for, and with whom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Line {
    /// The station's network.
    Station,
    /// The access point's.
    AccessPoint,
    /// The link of this client of the access point, whose first data it is: in no line of the
    /// interface, where it would stop the others.
    First(u8),
}

impl Line {
    const fn of(role: VifRole) -> Self {
        match role {
            VifRole::Station => Self::Station,
            VifRole::AccessPoint => Self::AccessPoint,
        }
    }

    /// Whether it waits for a client's link.
    const fn is_first(self) -> bool {
        matches!(self, Self::First(_))
    }

    /// The interface whose what waits in it is.
    const fn role(self) -> VifRole {
        match self {
            Self::Station => VifRole::Station,
            Self::AccessPoint | Self::First(_) => VifRole::AccessPoint,
        }
    }
}

/// The row of the clients' first data, whoever's.
const FIRSTS: Line = Line::First(0);

/// How many units of one client's first data are kept, and of all clients'.
const FIRST: usize = 2;
const FIRST_OF_ALL: usize = 4;

/// What is to be done with a unit of a client's first data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Stands {
    /// Its link carries: it waits for the network now, before what came later.
    Goes,
    /// The controller has not said.
    Waits,
    /// Its link is gone.
    Ends,
}

/// One that waits for its network.
#[derive(Clone, Debug)]
struct Waiting<H> {
    handle: H,
    line: Line,
    since: Instant,
    /// Its turn among all that wait, of both kinds.
    turn: u64,
    /// How many of its MSDUs the network has.
    gone: u16,
}

/// A unit's place in its line, while its next MSDUs are copied: it is back there by
/// [`Pressure::goes_on`].
#[must_use = "a unit with MSDUs left goes on waiting"]
#[derive(Debug)]
pub(super) struct GoesOn {
    line: Line,
    since: Instant,
    turn: u64,
    gone: u16,
}

/// What is copied of a unit now.
#[derive(Debug)]
pub(super) struct Part<P> {
    /// The MSDUs before it, which the network has.
    pub(super) skip: u16,
    /// Where each of its own goes.
    pub(super) places: P,
    /// What becomes of the unit behind it.
    pub(super) then: Then,
}

/// What becomes of a unit once a part of it was copied.
#[derive(Debug)]
pub(super) enum Then {
    /// Nothing is left: it goes back.
    Back,
    /// It waits with what is left.
    Waits(GoesOn),
}

/// A slot of what may wait.
///
/// Its tag is its own and nought for a free one, so that a table in which nothing waits is a clear of its
/// place, and no copy of constant memory.
#[derive(Clone, Debug)]
#[repr(u8)]
enum Slot<H, const N: usize> {
    Free,
    /// One waits.
    Waits {
        waiting: Waiting<H>,
        /// The next of its row; `None`: it is the last.
        behind: Option<Index<N>>,
    },
}

/// Those that wait in one line, or the clients' first data in one: linked in their turns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Row<const N: usize> {
    Empty,
    Of {
        first: Index<N>,
        last: Index<N>,
        /// How many they are: each unit that comes asks it, and forty may wait.
        count: Length<N>,
    },
}

impl<const N: usize> Row<N> {
    #[optimize(speed)] const fn count(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Of { count, .. } => count.get(),
        }
    }
}

/// The rows: a line's each, and that of the clients' first data.
const ROWS: usize = 3;

/// The slots of `N` that may wait, by their rows. A received frame and the pump's
/// deadline look at the rows first, and at no slot while none waits.
#[derive(Clone, Debug)]
struct Slots<H, const N: usize> {
    at: [Slot<H, N>; N],
    rows: [Row<N>; ROWS],
}

impl<H: Slotted<N>, const N: usize> Slots<H, N> {
    const fn new() -> Self {
        Self {
            at: [const { Slot::Free }; N],
            rows: [Row::Empty; ROWS],
        }
    }

    /// The row of `line`.
    fn row(line: Line) -> Index<ROWS> {
        Index::residue(match line {
            Line::Station => 0,
            Line::AccessPoint => 1,
            Line::First(_) => 2,
        })
    }

    /// `waiting` waits, in its handle's slot, in its turn: behind all of its row that began before
    /// it. One that begins is the last, and one that still waits the first.
    fn put(&mut self, waiting: Waiting<H>) {
        let (own, turn) = (waiting.handle.slot(), waiting.turn);
        let row = Self::row(waiting.line);
        let mut before = None;
        let mut next = match row.read(&self.rows) {
            Row::Empty => None,
            Row::Of { last, .. } if self.turn(last) < Some(turn) => {
                before = Some(last);
                None
            }
            Row::Of { first, .. } => Some(first),
        };
        while let Some(at) = next.filter(|at| self.turn(*at) < Some(turn)) {
            before = Some(at);
            next = self.behind(at);
        }
        *own.slot(&mut self.at) = Slot::Waits {
            waiting,
            behind: next,
        };
        if let Some(before) = before {
            self.follow(before, Some(own));
        }
        let row = row.slot(&mut self.rows);
        let count = Length::clamped(row.count().saturating_add(1));
        *row = match *row {
            Row::Empty => Row::Of {
                first: own,
                last: own,
                count,
            },
            Row::Of { first, last, .. } => Row::Of {
                first: if before.is_none() { own } else { first },
                last: if next.is_none() { own } else { last },
                count,
            },
        };
    }

    /// The turn of the one in the slot at `at`.
    fn turn(&self, at: Index<N>) -> Option<u64> {
        self.waits(at).map(|waiting| waiting.turn)
    }

    /// The one in the slot at `at`.
    fn waits(&self, at: Index<N>) -> Option<&Waiting<H>> {
        match at.entry(&self.at) {
            Slot::Waits { waiting, .. } => Some(waiting),
            Slot::Free => None,
        }
    }

    /// The next of its row behind the one in the slot at `at`.
    fn behind(&self, at: Index<N>) -> Option<Index<N>> {
        match at.entry(&self.at) {
            Slot::Waits { behind, .. } => *behind,
            Slot::Free => None,
        }
    }

    /// `next` is behind the one in the slot at `at` from now on.
    fn follow(&mut self, at: Index<N>, next: Option<Index<N>>) {
        if let Slot::Waits { behind, .. } = at.slot(&mut self.at) {
            *behind = next;
        }
    }

    /// The slots of `row`, in their turns.
    #[optimize(speed)] fn each(&self, row: Index<ROWS>) -> impl Iterator<Item = Index<N>> + '_ {
        let mut next = match row.read(&self.rows) {
            Row::Empty => None,
            Row::Of { first, .. } => Some(first),
        };
        // At most all of them.
        Index::<N>::every().map_while(move |_| {
            let at = next?;
            next = self.behind(at);
            Some(at)
        })
    }

    /// When the first of them is over, each by `bound`.
    ///
    /// A station's began to wait in their turns, so its first one is over first. An access point's did not: a
    /// client's first data has the turn of its coming, and waits for the network from later on.
    #[optimize(speed)] fn bound(&self, bound: impl Fn(&Waiting<H>) -> Option<Instant>) -> Option<Instant> {
        let station = Self::row(Line::Station);
        let others = Index::<ROWS>::every()
            .filter(|row| *row != station)
            .flat_map(|row| self.each(row))
            .filter_map(|at| self.waits(at));
        let first = self.first(VifRole::Station);
        let over = first.into_iter().chain(others).filter_map(&bound).min();
        #[cfg(test)]
        assert_eq!(over, self.iter().filter_map(bound).min());
        over
    }

    fn iter(&self) -> impl Iterator<Item = &Waiting<H>> {
        let rows = Index::<ROWS>::every();
        rows.flat_map(|row| self.each(row))
            .filter_map(|at| self.waits(at))
    }

    /// The one of `line` whose turn is first.
    #[optimize(speed)] fn first(&self, line: VifRole) -> Option<&Waiting<H>> {
        match Self::row(Line::of(line)).read(&self.rows) {
            Row::Empty => None,
            Row::Of { first, .. } => self.waits(first),
        }
    }

    /// The one of `line` whose turn is first, taken out; `None`: none waits.
    fn pop(&mut self, line: VifRole) -> Option<Waiting<H>> {
        self.pop_where(Line::of(line), |_| true)
    }

    /// The first in the row of `line` that `is`, taken out; `None`: none is.
    #[optimize(speed)] fn pop_where(&mut self, line: Line, is: impl Fn(&Waiting<H>) -> bool) -> Option<Waiting<H>> {
        let row = Self::row(line);
        let mut before = None;
        let at = self.each(row).find(|at| {
            let found = self.waits(*at).is_some_and(&is);
            if !found {
                before = Some(*at);
            }
            found
        })?;
        let Slot::Waits {
            waiting,
            behind: next,
        } = core::mem::replace(at.slot(&mut self.at), Slot::Free)
        else {
            return None;
        };
        if let Some(before) = before {
            self.follow(before, next);
        }
        let row = row.slot(&mut self.rows);
        let count = Length::clamped(row.count().saturating_sub(1));
        if let Row::Of { first, last, .. } = *row {
            *row = match (before, next) {
                (None, None) => Row::Empty,
                (None, Some(next)) => Row::Of {
                    first: next,
                    last,
                    count,
                },
                (Some(before), None) => Row::Of {
                    first,
                    last: before,
                    count,
                },
                (Some(_), Some(_)) => Row::Of { first, last, count },
            };
        }
        Some(waiting)
    }

    /// How many wait.
    #[optimize(speed)] fn count(&self) -> usize {
        let count = self
            .rows
            .iter()
            .fold(0_usize, |all, row| all.saturating_add(row.count()));
        #[cfg(test)]
        assert_eq!(count, self.iter().count());
        count
    }

    /// How many wait for a network, all but the clients' first data.
    #[optimize(speed)] fn for_a_network(&self) -> usize {
        let firsts = Self::row(FIRSTS).read(&self.rows).count();
        self.count().saturating_sub(firsts)
    }
}

/// One of the two kinds.
#[derive(Debug)]
pub(super) enum Kind<U, A> {
    /// In a staging place.
    Unit(U),
    /// In no place.
    Aside(A),
}

/// What the core decided, the handle with it; or that it keeps it.
#[derive(Debug)]
pub(super) enum Decision<L, U, A, T, W, C, P> {
    /// Lend the unit to the network, its one MSDU with it: one unit more the
    /// network of the peer `W` holds.
    Lend(L, T, C, W),
    /// Copy a part of its frames into the network's storage, or all of them.
    Copy(U, T, Part<P>),
    /// Copy the one frame of what holds no place.
    CopyAside(A, P),
    /// Refused, for the reason: back to where it lay, so many MSDUs of it counted.
    Refused(Kind<U, A>, RxRefusal, u16),
    /// The core keeps it: it waits (one offered), or still waits at the head, or
    /// none waits (the round goes on to the reorder and the ring).
    Kept,
}

/// The pressure rule's state: what waits, each with its moment and its turn; how
/// long one may wait; the units the network holds.
#[derive(Clone, Debug)]
pub(super) struct Pressure<U, A, const UNITS: usize, const ASIDES: usize> {
    units: Slots<U, UNITS>,
    asides: Slots<A, ASIDES>,
    /// The next one's turn.
    turn: u64,
    late: Duration,
    /// How long a client's first data waits for its link, from the message that lets it go.
    first: Duration,
    lent: u8,
    reading: Reading,
    in_parts: UnitsInParts,
}

impl<U: Unit<UNITS>, A: Slotted<ASIDES>, const UNITS: usize, const ASIDES: usize>
    Pressure<U, A, UNITS, ASIDES>
{
    pub(super) const fn new(late: Duration) -> Self {
        Self {
            units: Slots::new(),
            asides: Slots::new(),
            turn: 0,
            late,
            first: Duration::ZERO,
            lent: 0,
            reading: Reading::Reads,
            in_parts: UnitsInParts {
                begun: 0,
                lost: 0,
                gave_way: 0,
            },
        }
    }

    /// A unit waits `late` for its network at the most, and a client's first data `first` for its
    /// link.
    pub(super) const fn waits_for(&mut self, late: Duration, first: Duration) {
        self.late = late;
        self.first = first;
    }

    /// Whether a round reads the ring.
    #[optimize(speed)] pub(super) const fn reading(&self) -> Reading {
        self.reading
    }

    /// The places ran out, and one of them waits for a network.
    pub(super) const fn ran_out(&mut self) {
        self.reading = Reading::Drains;
    }

    /// The ring is read again where nobody waits for a network any more. A client's first data waits for its
    /// link and is not asked.
    #[optimize(speed)] pub(super) fn drained(&mut self) {
        if self.units.for_a_network() == 0 && self.asides.count() == 0 {
            self.reading = Reading::Reads;
        }
    }

    /// Where the next place comes from, of the `staging` of the port, `outside` of them the reorder's.
    #[optimize(speed)] pub(super) fn frees(&self, outside: Length<PLACES>, staging: usize) -> Frees {
        let kept = outside.get().saturating_add(usize::from(self.lent));
        let waits = self.units.count();
        if kept.saturating_add(waits) < staging {
            Frees::Free
        } else if self.units.for_a_network() != 0 {
            Frees::Waiting
        } else {
            Frees::Nobody
        }
    }

    /// The controller was lent a unit.
    pub(super) const fn lends(&mut self) {
        self.lent = self.lent.saturating_add(1);
    }

    /// The network and the controller gave `reclaimed` units back.
    #[optimize(speed)] pub(super) fn reclaimed(&mut self, reclaimed: usize) {
        self.lent = self
            .lent
            .saturating_sub(u8::try_from(reclaimed).unwrap_or(u8::MAX));
    }

    /// The units of which the network got a part before the rest.
    pub(super) const fn in_parts(&self) -> UnitsInParts {
        self.in_parts
    }

    /// The units that wait.
    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        self.units.count() + self.asides.count()
    }

    /// The units the network holds.
    #[cfg(test)]
    pub(super) const fn lent(&self) -> u8 {
        self.lent
    }

    /// What waits, in its turn, each with its moment.
    #[cfg(test)]
    pub(super) fn queue(&self) -> std::vec::Vec<(Kind<&U, &A>, Instant)> {
        let units = self.units.iter();
        let asides = self.asides.iter();
        let mut all: std::vec::Vec<_> = units
            .map(|waiting| (waiting.turn, Kind::Unit(&waiting.handle), waiting.since))
            .chain(
                asides.map(|waiting| (waiting.turn, Kind::Aside(&waiting.handle), waiting.since)),
            )
            .collect();
        all.sort_unstable_by_key(|(turn, ..)| *turn);
        all.into_iter()
            .map(|(_, handle, since)| (handle, since))
            .collect()
    }

    /// The core's state for a search that merges equal states: each waiting
    /// one's name (`name`), with the order of its deadline among the
    /// waiting and the place of each of `gaps` in the same order (the values go, the
    /// order stays), and the units lent.
    #[cfg(test)]
    pub(super) fn key(
        &self,
        gaps: &[Option<Instant>],
        name: impl Fn(&Kind<&U, &A>) -> u8,
    ) -> std::string::String {
        let queue = self.queue();
        let deadlines = || queue.iter().map(|(_, since)| since.checked_add(self.late));
        let open = gaps.iter().copied().filter(Option::is_some);
        let mut order: std::vec::Vec<Option<Instant>> = deadlines().chain(open).collect();
        order.sort_unstable();
        order.dedup();
        let rank = |at: Option<Instant>| order.iter().position(|seen| *seen == at);
        let waiting: std::vec::Vec<(u8, Option<usize>)> = queue
            .iter()
            .zip(deadlines())
            .map(|((handle, _), at)| (name(handle), rank(at)))
            .collect();
        let gaps: std::vec::Vec<Option<usize>> = gaps
            .iter()
            .map(|gap| gap.and_then(|gap| rank(Some(gap))))
            .collect();
        std::format!("{waiting:?}|gaps {gaps:?}|lent {}", self.lent)
    }

    /// The first bound of what waits: its moment and `late`.
    #[optimize(speed)] pub(super) fn bound(&self) -> Option<Instant> {
        let units = self.units.bound(|waiting| self.over(waiting));
        let asides = self.asides.bound(|waiting| self.over(waiting));
        units.into_iter().chain(asides).min()
    }

    /// When `waiting` is over.
    fn over<H>(&self, waiting: &Waiting<H>) -> Option<Instant> {
        let wait = if waiting.line.is_first() {
            self.first
        } else {
            self.late
        };
        waiting.since.checked_add(wait)
    }

    /// Look at the clients' first data at `now`: what goes waits for the network from now on, in
    /// its turn, and one that waited too long, or whose link is gone, is given back. `None`: none
    /// is left to give back.
    #[optimize(speed)] pub(super) fn first_data(&mut self, stands: impl Fn(&U) -> Stands, now: Instant) -> Option<U> {
        let goes = |waiting: &Waiting<U>| {
            waiting.line.is_first() && stands(&waiting.handle) == Stands::Goes
        };
        while let Some(waiting) = self.units.pop_where(FIRSTS, goes) {
            self.units.put(Waiting {
                line: Line::AccessPoint,
                since: now,
                ..waiting
            });
        }
        let first = self.first;
        let over = |waiting: &Waiting<U>| {
            let until = waiting.since.checked_add(first);
            waiting.line.is_first()
                && (stands(&waiting.handle) == Stands::Ends
                    || until.is_some_and(|until| until <= now))
        };
        self.units
            .pop_where(FIRSTS, over)
            .map(|waiting| waiting.handle)
    }

    /// The link of client `peer` ends, or its key goes: one of its first data; `None`: none is left.
    pub(super) fn first_data_of(&mut self, peer: u8) -> Option<U> {
        let line = Line::First(peer);
        let ended = self.units.pop_where(line, |waiting| waiting.line == line)?;
        Some(ended.handle)
    }

    /// One of what waits in `line`, its head first: an interface's go back as its data
    /// stops. `None` when none is left.
    pub(super) fn withdraw(&mut self, line: VifRole) -> Option<Kind<U, A>> {
        let units = &mut self.units;
        let unit = units
            .pop(line)
            .or_else(|| units.pop_where(FIRSTS, |waiting| waiting.line.role() == line));
        if let Some(unit) = unit {
            return Some(Kind::Unit(unit.handle));
        }
        let Some(aside) = self.asides.pop(line) else {
            // The other interface's data flows on, and no round of its own has to come for this.
            self.drained();
            return None;
        };
        Some(Kind::Aside(aside.handle))
    }

    /// The head of `line`, decided with what `unit` or `aside` reads of it: a held link's
    /// and a late one are refused; else it is
    /// delivered while its network has room, or still waits.
    #[optimize(speed)] pub(super) fn next<T, W, R: Takes>(
        &mut self,
        line: VifRole,
        unit: impl FnOnce(&U) -> (Need<T>, Link<W>),
        aside: impl FnOnce(&A) -> Link<W>,
        asks: impl FnOnce(&W) -> R,
        now: Instant,
    ) -> Decision<U::Lendable, U, A, T, W, R::Cell, R::Places> {
        let first = |unit: Option<u64>, aside: Option<u64>| match (unit, aside) {
            (Some(unit), Some(aside)) => unit < aside,
            (_, aside) => aside.is_none(),
        };
        let units_turn = first(
            self.units.first(line).map(|waiting| waiting.turn),
            self.asides.first(line).map(|waiting| waiting.turn),
        );
        if units_turn {
            // It is read where it waits, and leaves its line for what becomes of it.
            let Some(head) = self.units.first(line) else {
                return Decision::Kept;
            };
            let (need, link) = unit(&head.handle);
            let goes = match need {
                Need::Data(data, count) => {
                    let left = count.saturating_sub(head.gone);
                    match self.goes(link, head.since, now) {
                        Ok(to) => {
                            let asked = asks(&to);
                            if asked.room() == Room::NoneYet {
                                return Decision::Kept;
                            }
                            Ok((data, to, asked, left))
                        }
                        Err(reason) => Err((reason, left)),
                    }
                }
                // The offer refuses such a unit at once, and the bytes of one that waits
                // stay as they were offered: at the head it is refused for its reason.
                Need::Unread(reason) => Err((reason, 1)),
            };
            let Some(head) = self.units.pop(line) else {
                return Decision::Kept;
            };
            let (data, to, asked, count) = match goes {
                Ok(goes) => goes,
                Err((reason, left)) => {
                    if head.gone != 0 {
                        self.loses(left);
                    }
                    return Decision::Refused(Kind::Unit(head.handle), reason, left);
                }
            };
            let Waiting {
                handle,
                line,
                since,
                turn,
                gone,
            } = head;
            let waits = |gone| GoesOn {
                line,
                since,
                turn,
                gone,
            };
            let place = (Place::Held, waits);
            match self.delivers(handle, (data, to), (gone, count), place, asked) {
                Ok(decision) => decision,
                Err(unit) => {
                    self.goes_on(unit, waits(gone));
                    Decision::Kept
                }
            }
        } else {
            let Some(head) = self.asides.pop(line) else {
                return Decision::Kept;
            };
            let to = match self.goes(aside(&head.handle), head.since, now) {
                Ok(to) => to,
                Err(reason) => return Decision::Refused(Kind::Aside(head.handle), reason, 1),
            };
            match asks(&to).places(NonZeroU16::MIN) {
                GivesPlaces::Places(places) => Decision::CopyAside(head.handle, places),
                GivesPlaces::NoneYet => {
                    self.asides.put(head);
                    Decision::Kept
                }
            }
        }
    }

    /// To whom the head, waiting `since`, goes.
    ///
    /// # Errors
    ///
    /// Why it goes to nobody, whatever room there is.
    fn goes<W>(&self, link: Link<W>, since: Instant, now: Instant) -> Result<W, RxRefusal> {
        let Link::Carrying(to) = link else {
            return Err(RxRefusal::LinkHeld);
        };
        let late = now
            .checked_duration_since(since)
            .is_some_and(|waited| waited >= self.late);
        if late { Err(RxRefusal::Late) } else { Ok(to) }
    }

    /// A unit for the network in its order: one that does not decapsulate
    /// refused for its reason; a held link's refused; behind
    /// one that waits it waits too (the room has two dimensions: a
    /// later unit could be lent where the waiting one cannot be copied),
    /// else it is delivered, or waits, in the last free place too.
    #[optimize(speed)] pub(super) fn offer<T, W, R: Takes>(
        &mut self,
        unit: U,
        line: VifRole,
        (need, link, asks): (Need<T>, Link<W>, impl FnOnce(&W) -> R),
        places: Places,
        now: Instant,
    ) -> Decision<U::Lendable, U, A, T, W, R::Cell, R::Places> {
        // A unit that does not decapsulate is never delivered: refused for
        // its own defect at once, whatever waits, its place and its link.
        let (data, count) = match need {
            Need::Unread(reason) => return Decision::Refused(Kind::Unit(unit), reason, 1),
            Need::Data(data, count) => (data, count),
        };
        let place = self.place(places);
        let to = match link {
            Link::Carrying(to) => to,
            Link::First(peer, since) => {
                return self.keeps_first((unit, count), (peer, since), place, now);
            }
            Link::Held => return Decision::Refused(Kind::Unit(unit), RxRefusal::LinkHeld, count),
        };
        let turn = self.next_turn();
        let waits = |gone| GoesOn {
            line: Line::of(line),
            since: now,
            turn,
            gone,
        };
        let unit = if self.none_waits(line) {
            let asked = asks(&to);
            match self.delivers(unit, (data, to), (0, count), (place, waits), asked) {
                Ok(decision) => return decision,
                Err(unit) => unit,
            }
        } else {
            unit
        };
        self.goes_on(unit, waits(0));
        Decision::Kept
    }

    /// The port's ring stands for the place of a unit of `line` that lies in the last of its kind: it is out of
    /// the line, wherever it was there, with the MSDUs that are left of it, `count` in all. [`Decision::Kept`]:
    /// the line has none.
    pub(super) fn gives_way<T, W, C, P>(
        &mut self,
        line: VifRole,
        count: impl FnOnce(&U) -> u16,
    ) -> Decision<U::Lendable, U, A, T, W, C, P> {
        let last = |waiting: &Waiting<U>| waiting.handle.lies() == Lies::InTheLast;
        let Some(waiting) = self.units.pop_where(Line::of(line), last) else {
            return Decision::Kept;
        };
        let left = count(&waiting.handle).saturating_sub(waiting.gone);
        if waiting.gone != 0 {
            self.loses(left);
        }
        self.in_parts.gave_way = self.in_parts.gave_way.saturating_add(left);
        Decision::Refused(Kind::Unit(waiting.handle), RxRefusal::NoPlaceToWait, left)
    }

    /// `unit` waits with what is left of it, where it was before a part of it was copied.
    pub(super) fn goes_on(
        &mut self,
        unit: U,
        GoesOn {
            line,
            since,
            turn,
            gone,
        }: GoesOn,
    ) {
        self.units.put(Waiting {
            handle: unit,
            line,
            since,
            turn,
            gone,
        });
    }

    /// Keep `unit` of `count` MSDUs, of the first data of a client whose message came at `since`, while its client
    /// and all of them have fewer than their number, and a place stays free. One that the network is
    /// not lent is kept for no link.
    fn keeps_first<T, W, C, P>(
        &mut self,
        (unit, count): (U, u16),
        (peer, since): (u8, Instant),
        place: Place,
        now: Instant,
    ) -> Decision<U::Lendable, U, A, T, W, C, P> {
        let line = Line::First(peer);
        let of_all = self.units.iter().filter(|waiting| waiting.line.is_first());
        let of_it = self.units.iter().filter(|waiting| waiting.line == line);
        let over = since
            .checked_add(self.first)
            .is_none_or(|until| until <= now);
        if over || of_all.count() >= FIRST_OF_ALL || of_it.count() >= FIRST || place == Place::Last
        {
            return Decision::Refused(Kind::Unit(unit), RxRefusal::LinkHeld, count);
        }
        let unit = match unit.lendable() {
            Ok(unit) => unit.into(),
            Err(unit) => {
                return Decision::Refused(Kind::Unit(unit), RxRefusal::LinkHeld, count);
            }
        };
        let turn = self.next_turn();
        self.units.put(Waiting {
            handle: unit,
            line,
            since,
            turn,
            gone: 0,
        });
        Decision::Kept
    }

    /// The same of what holds no place, one frame to copy: it takes none by
    /// waiting.
    #[cold]
    #[inline(never)]
    pub(super) fn offer_aside<T, W, R: Takes>(
        &mut self,
        aside: A,
        (line, link): (VifRole, Link<W>),
        asks: impl FnOnce(&W) -> R,
        now: Instant,
    ) -> Decision<U::Lendable, U, A, T, W, R::Cell, R::Places> {
        let Link::Carrying(to) = link else {
            return Decision::Refused(Kind::Aside(aside), RxRefusal::LinkHeld, 1);
        };
        if self.none_waits(line)
            && let GivesPlaces::Places(places) = asks(&to).places(NonZeroU16::MIN)
        {
            return Decision::CopyAside(aside, places);
        }
        let turn = self.next_turn();
        self.asides.put(Waiting {
            handle: aside,
            line: Line::of(line),
            since: now,
            turn,
            gone: 0,
        });
        Decision::Kept
    }

    /// Whether nothing of `line` waits.
    #[optimize(speed)] fn none_waits(&self, line: VifRole) -> bool {
        self.units.first(line).is_none() && self.asides.first(line).is_none()
    }

    /// The turn of one that begins to wait: after every one that did.
    #[optimize(speed)] fn next_turn(&mut self) -> u64 {
        let turn = self.turn;
        // One a frame: 2^64 of them never come.
        self.turn = turn.wrapping_add(1);
        turn
    }

    /// Ask for a cell for `unit`, whose network is `asked`, unless a part of it was copied, and for places to copy into
    /// before one at the last place: of its MSDUs the network has `gone`, and `left`, one at least, it has not. What is
    /// copied is as many of those as it gives places for, and the rest waits as `waits` says it.
    ///
    /// # Errors
    ///
    /// The unit: the network gives nothing for any of it.
    #[expect(
        clippy::type_complexity,
        reason = "the decision's types are its unit's, its network's and its caller's"
    )]
    #[optimize(speed)] fn delivers<T, W, R: Takes>(
        &mut self,
        unit: U,
        (data, to): (T, W),
        (gone, left): (u16, u16),
        (place, waits): (Place, impl FnOnce(u16) -> GoesOn),
        asked: R,
    ) -> Result<Decision<U::Lendable, U, A, T, W, R::Cell, R::Places>, U> {
        let Some(most) = NonZeroU16::new(left) else {
            return Err(unit);
        };
        let whole = if gone == 0 {
            unit.lendable()
        } else {
            Err(unit)
        };
        let (unit, places) = match whole {
            Ok(unit) => {
                let first = match place {
                    Place::Held => First::Cell,
                    Place::Last => First::Places,
                };
                match asked.give(first, most) {
                    Gives::Cell(cell) => {
                        self.lent = self.lent.saturating_add(1);
                        return Ok(Decision::Lend(unit, data, cell, to));
                    }
                    Gives::Places(places) => (unit.into(), places),
                    Gives::NoneYet => return Err(unit.into()),
                }
            }
            Err(unit) => match asked.places(most) {
                GivesPlaces::Places(places) => (unit, places),
                GivesPlaces::NoneYet => return Err(unit),
            },
        };
        let count = places.count();
        let rest = left.saturating_sub(count);
        if rest != 0 && gone == 0 {
            self.in_parts.begun = self.in_parts.begun.saturating_add(1);
        }
        let then = match rest {
            0 => Then::Back,
            _ => Then::Waits(waits(gone.saturating_add(count))),
        };
        let part = Part {
            skip: gone,
            places,
            then,
        };
        Ok(Decision::Copy(unit, data, part))
    }

    /// So many MSDUs of a unit that was begun go to nobody.
    fn loses(&mut self, msdus: u16) {
        self.in_parts.lost = self.in_parts.lost.saturating_add(msdus);
    }

    /// Where one more unit would hold its place, beside those the core's units
    /// take and those taken outside it.
    #[optimize(speed)] pub(super) fn place(&self, Places { outside, staging }: Places) -> Place {
        let taken = outside
            .get()
            .saturating_add(usize::from(self.lent))
            .saturating_add(self.units.count());
        if taken.saturating_add(1) < staging {
            Place::Held
        } else {
            Place::Last
        }
    }
}

/// Where a unit offered holds its place: one it held, or the last free one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Place {
    Held,
    /// The unit is in the last one: it is lent there only where it cannot be copied.
    Last,
}

#[cfg(test)]
mod tests;
