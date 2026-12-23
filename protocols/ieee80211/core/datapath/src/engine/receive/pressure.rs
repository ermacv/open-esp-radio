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
//! - A unit is delivered when nothing waits and the network has room: lent
//!   when it may be, else copied; else it waits behind, in the order of its
//!   moment.
//! - A unit keeps a place (lent or waiting) only while a place stays free
//!   beside all that are taken, the one the control plane passes through: in
//!   the last place it is copied, when nothing waits and the network can
//!   copy it, or refused for no place to wait. A newcomer from the ring can
//!   be in it, or, when the reorder keeps the newcomer or lets it go behind
//!   others, the first unit the reorder lets go.
//! - A unit that does not decapsulate is refused for its reason when it is
//!   offered: it never waits and keeps no place past the round.
//! - A unit that waited `late` from its own moment is refused at the head,
//!   every late head in one round; a held link's unit is refused when it
//!   reaches the head; a stopping interface's goes back wherever it stands
//!   ([`Pressure::withdraw`]).

use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_bounded::Index;

use super::{Copies, CopyPermit, LendPermit, Room, RxRefusal};

/// What a unit needs of the network, read by the round from its bytes: its
/// frames `T`, which lie in the round's list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Need<'f, L, T> {
    /// One MSDU the network may borrow in place, or copy; `L` is the unit's proof
    /// that it can be lent.
    Lendable(L, &'f T),
    /// Frames to copy, each one (an A-MSDU's MSDUs, or a unit the network
    /// may not borrow).
    Copies(&'f [T]),
    /// Its bytes do not decapsulate: it is refused for the reason when it
    /// is offered, before the queue, its place and its link (a refusal
    /// keeps no order).
    Unread(RxRefusal),
}

/// Whether a unit's link carries its data, as the controller left it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Link {
    Carrying,
    /// The controller holds it (or the frame is of no link of ours).
    Held,
}

/// The port's places as a round finds them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Places {
    /// Those taken outside the core: the reorder's retained.
    pub(super) outside: usize,
    /// All of them.
    pub(super) staging: usize,
}

/// A handle that has a slot of its own among `N` in which it may wait: no two that
/// exist at once have the same. It is moved in, so one that waits is offered by
/// nobody, and its slot is empty when it comes.
pub(super) trait Slotted<const N: usize> {
    fn slot(&self) -> Index<N>;
}

/// One that waits for the network.
#[derive(Clone, Debug)]
struct Waiting<H> {
    handle: H,
    since: Instant,
    /// Its turn among all that wait, of both kinds.
    turn: u64,
}

/// A slot of what may wait.
#[derive(Clone, Debug)]
enum Slot<H> {
    Free,
    Waits(Waiting<H>),
}

/// The slots of `N` that may wait, and how many do: a received frame asks that
/// first, and looks at no slot while none does.
#[derive(Clone, Debug)]
struct Slots<H, const N: usize> {
    at: [Slot<H>; N],
    wait: usize,
}

impl<H: Slotted<N>, const N: usize> Slots<H, N> {
    const fn new() -> Self {
        Self {
            at: [const { Slot::Free }; N],
            wait: 0,
        }
    }

    /// `waiting` waits, in its handle's slot.
    fn put(&mut self, waiting: Waiting<H>) {
        let own = waiting.handle.slot();
        *own.slot(&mut self.at) = Slot::Waits(waiting);
        self.wait = self.wait.saturating_add(1);
    }

    fn iter(&self) -> impl Iterator<Item = &Waiting<H>> {
        self.at.iter().filter_map(|slot| match slot {
            Slot::Waits(waiting) => Some(waiting),
            Slot::Free => None,
        })
    }

    /// The one whose turn is first.
    fn first(&self) -> Option<&Waiting<H>> {
        if self.wait == 0 {
            return None;
        }
        self.iter().min_by_key(|waiting| waiting.turn)
    }

    /// The first slot's that `goes`, taken out of its turn; `None`: none.
    fn take(&mut self, goes: impl Fn(&H) -> bool) -> Option<H> {
        let found = self
            .at
            .iter_mut()
            .find(|slot| matches!(slot, Slot::Waits(waiting) if goes(&waiting.handle)))?;
        match core::mem::replace(found, Slot::Free) {
            Slot::Waits(waiting) => {
                self.wait = self.wait.saturating_sub(1);
                Some(waiting.handle)
            }
            Slot::Free => None,
        }
    }

    /// The one whose turn is first, taken out; `None`: none waits.
    fn pop(&mut self) -> Option<Waiting<H>> {
        let slot = self.first()?.handle.slot().slot(&mut self.at);
        self.wait = self.wait.saturating_sub(1);
        match core::mem::replace(slot, Slot::Free) {
            Slot::Waits(waiting) => Some(waiting),
            Slot::Free => None,
        }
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
pub(super) enum Decision<'f, U, A, L, T> {
    /// Lend the unit to the network, its one MSDU with it: one unit more the
    /// network holds.
    Lend(U, L, &'f T, LendPermit),
    /// Copy its frames into the network's storage, each with its permit; its
    /// place comes back at the round's close.
    Copy(U, Copies<'f, T>),
    /// Copy the one frame of what holds no place.
    CopyAside(A, CopyPermit),
    /// Refused, for the reason: back to where it lay, counted.
    Refused(Kind<U, A>, RxRefusal),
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
    lent: u8,
}

impl<U: Slotted<UNITS>, A: Slotted<ASIDES>, const UNITS: usize, const ASIDES: usize>
    Pressure<U, A, UNITS, ASIDES>
{
    pub(super) const fn new(late: Duration) -> Self {
        Self {
            units: Slots::new(),
            asides: Slots::new(),
            turn: 0,
            late,
            lent: 0,
        }
    }

    /// The network gave `reclaimed` units back.
    pub(super) fn reclaimed(&mut self, reclaimed: usize) {
        self.lent = self
            .lent
            .saturating_sub(u8::try_from(reclaimed).unwrap_or(u8::MAX));
    }

    /// The units that wait.
    #[cfg(test)]
    pub(super) fn waiting(&self) -> usize {
        self.units.wait + self.asides.wait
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

    /// The head's bound: its moment and `late`.
    pub(super) fn bound(&self) -> Option<Instant> {
        let unit = self.units.first().map(|waiting| waiting.since);
        let aside = self.asides.first().map(|waiting| waiting.since);
        // The one whose turn is first began to wait first.
        unit.into_iter().chain(aside).min()?.checked_add(self.late)
    }

    /// One of what waits, wherever it stands, that `unit` or `aside` says is to go back: an
    /// interface's, as its data stops. `None` when none is left.
    pub(super) fn withdraw(
        &mut self,
        unit: impl Fn(&U) -> bool,
        aside: impl Fn(&A) -> bool,
    ) -> Option<Kind<U, A>> {
        let found = self.units.take(unit).map(Kind::Unit);
        found.or_else(|| self.asides.take(aside).map(Kind::Aside))
    }

    /// The head, decided with what `unit` or `aside` reads of it: a held link's and a late one are refused; else it is
    /// delivered while the network has room, or still waits.
    pub(super) fn next<'f, L, T>(
        &mut self,
        unit: impl FnOnce(&U) -> (Need<'f, L, T>, Link),
        aside: impl FnOnce(&A) -> Link,
        now: Instant,
        room: &mut Room,
    ) -> Decision<'f, U, A, L, T> {
        let first = |unit: Option<u64>, aside: Option<u64>| match (unit, aside) {
            (Some(unit), Some(aside)) => unit < aside,
            (_, aside) => aside.is_none(),
        };
        let units_turn = first(
            self.units.first().map(|waiting| waiting.turn),
            self.asides.first().map(|waiting| waiting.turn),
        );
        if units_turn {
            let Some(head) = self.units.pop() else {
                return Decision::Kept;
            };
            let (need, link) = unit(&head.handle);
            if let Some(reason) = self.stays(link, head.since, now) {
                return Decision::Refused(Kind::Unit(head.handle), reason);
            }
            match room_for(need, Place::Held, room) {
                Some(answer) => self.decided(head.handle, answer),
                None => {
                    self.units.put(head);
                    Decision::Kept
                }
            }
        } else {
            let Some(head) = self.asides.pop() else {
                return Decision::Kept;
            };
            if let Some(reason) = self.stays(aside(&head.handle), head.since, now) {
                return Decision::Refused(Kind::Aside(head.handle), reason);
            }
            match room.copy() {
                Some(permit) => Decision::CopyAside(head.handle, permit),
                None => {
                    self.asides.put(head);
                    Decision::Kept
                }
            }
        }
    }

    /// Why the head, waiting `since`, does not go to the network, whatever room it has.
    fn stays(&self, link: Link, since: Instant, now: Instant) -> Option<RxRefusal> {
        let late = now
            .checked_duration_since(since)
            .is_some_and(|waited| waited >= self.late);
        match (link, late) {
            (Link::Held, _) => Some(RxRefusal::LinkHeld),
            (Link::Carrying, true) => Some(RxRefusal::Late),
            (Link::Carrying, false) => None,
        }
    }

    /// A unit for the network in its order: one that does not decapsulate
    /// refused for its reason; a held link's refused; behind
    /// one that waits it waits too (the room has two dimensions: a
    /// later unit could be lent where the waiting one cannot be copied),
    /// else it is delivered; one in the last free place keeps no place.
    pub(super) fn offer<'f, L, T>(
        &mut self,
        unit: U,
        (need, link): (Need<'f, L, T>, Link),
        places: Places,
        now: Instant,
        room: &mut Room,
    ) -> Decision<'f, U, A, L, T> {
        // A unit that does not decapsulate is never delivered: refused for
        // its own defect at once, whatever waits, its place and its link.
        let need = match need {
            Need::Unread(reason) => return Decision::Refused(Kind::Unit(unit), reason),
            need @ (Need::Lendable(..) | Need::Copies(_)) => need,
        };
        if link == Link::Held {
            return Decision::Refused(Kind::Unit(unit), RxRefusal::LinkHeld);
        }
        let place = self.place(places);
        if self.none_waits()
            && let Some(answer) = room_for(need, place, room)
        {
            return self.decided(unit, answer);
        }
        if place == Place::Last {
            return Decision::Refused(Kind::Unit(unit), RxRefusal::NoPlaceToWait);
        }
        let turn = self.next_turn();
        self.units.put(Waiting {
            handle: unit,
            since: now,
            turn,
        });
        Decision::Kept
    }

    /// The same of what holds no place, one frame to copy: it takes none by
    /// waiting.
    pub(super) fn offer_aside<L, T>(
        &mut self,
        aside: A,
        link: Link,
        now: Instant,
        room: &mut Room,
    ) -> Decision<'static, U, A, L, T> {
        if link == Link::Held {
            return Decision::Refused(Kind::Aside(aside), RxRefusal::LinkHeld);
        }
        if self.none_waits()
            && let Some(permit) = room.copy()
        {
            return Decision::CopyAside(aside, permit);
        }
        let turn = self.next_turn();
        self.asides.put(Waiting {
            handle: aside,
            since: now,
            turn,
        });
        Decision::Kept
    }

    fn none_waits(&self) -> bool {
        self.units.wait == 0 && self.asides.wait == 0
    }

    /// The turn of one that begins to wait: after every one that did.
    fn next_turn(&mut self) -> u64 {
        let turn = self.turn;
        // One a frame: 2^64 of them never come.
        self.turn = turn.wrapping_add(1);
        turn
    }

    /// What was decided of a unit, carried to its handle: a loan counted.
    fn decided<'f, L, T>(&mut self, unit: U, answer: Answer<'f, L, T>) -> Decision<'f, U, A, L, T> {
        match answer {
            Answer::Lend(loan, frame, permit) => {
                self.lent = self.lent.saturating_add(1);
                Decision::Lend(unit, loan, frame, permit)
            }
            Answer::Copy(copies) => Decision::Copy(unit, copies),
            Answer::Refuse(reason) => Decision::Refused(Kind::Unit(unit), reason),
        }
    }

    /// Where one more unit would hold its place, beside those the core's units
    /// take and those taken outside it.
    pub(super) fn place(&self, Places { outside, staging }: Places) -> Place {
        let taken = outside
            .saturating_add(usize::from(self.lent))
            .saturating_add(self.units.wait);
        if taken.saturating_add(1) < staging {
            Place::Held
        } else {
            Place::Last
        }
    }
}

/// Lend while the network has room to borrow (a unit at the last place
/// keeps none: not a loan), else copy while it has room to copy; `None`:
/// it waits. A unit that does not decapsulate is refused for its reason.
fn room_for<'f, L, T>(
    need: Need<'f, L, T>,
    place: Place,
    room: &mut Room,
) -> Option<Answer<'f, L, T>> {
    let frames = match need {
        Need::Lendable(loan, frame) => {
            if place == Place::Held
                && let Some(permit) = room.lend()
            {
                return Some(Answer::Lend(loan, frame, permit));
            }
            core::slice::from_ref(frame)
        }
        Need::Copies(frames) => frames,
        // The offer refuses such a unit at once, and the bytes of one that waits
        // stay as they were offered: at the head it is refused for its reason.
        Need::Unread(reason) => return Some(Answer::Refuse(reason)),
    };
    room.copies(frames).map(Answer::Copy)
}

/// Where a unit offered holds its place: one it held, or the last free one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Place {
    Held,
    /// The unit is in the last one: it is not to stay there.
    Last,
}

/// What the core decided of a unit, before the handle is joined to it.
enum Answer<'f, L, T> {
    Lend(L, &'f T, LendPermit),
    Copy(Copies<'f, T>),
    Refuse(RxRefusal),
}

#[cfg(test)]
mod tests;
