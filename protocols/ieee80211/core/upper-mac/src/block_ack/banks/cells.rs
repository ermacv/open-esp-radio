//! The cells of the frames that the agreements retain.
//!
//! A cell is the only record of its frame, and what it is says which list it is on: those that are free, the last
//! one that was freed first, and those that were released, in the order of their release. One function writes a cell and its
//! list ([`Cells::becomes`]). A list holds numbers, and each cell names the next one of its own.

use oer_portable_values_bounded::{Index, Length};

/// A cell of a retained frame.
///
/// `Fresh` is a zero octet, so that a table of them is a clear and no copy of constant memory.
#[repr(u8)]
enum Cell<F, const FRAMES: usize> {
    /// Never used, and on no list.
    Fresh,
    /// Free, and the one to be used behind it.
    Free(Next<FRAMES>),
    /// In its agreement's window, whose slot names it.
    Retained(F),
    /// Released, and the one that was released behind it.
    Released(F, Next<FRAMES>),
}

/// A cell's number, an octet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Place<const FRAMES: usize>(u8);

impl<const FRAMES: usize> Place<FRAMES> {
    const fn of(at: Index<FRAMES>) -> Self {
        const {
            if FRAMES > 1 << u8::BITS {
                panic!("an octet numbers the cells");
            }
        }
        Self(at.to_u8())
    }

    fn at(self) -> Index<FRAMES> {
        Index::residue(usize::from(self.0))
    }
}

/// What lies behind a cell on its list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next<const FRAMES: usize> {
    Nothing,
    Cell(Place<FRAMES>),
}

/// The released ones, in their order.
#[derive(Clone, Copy)]
enum Line<const FRAMES: usize> {
    Empty,
    Of {
        first: Place<FRAMES>,
        last: Place<FRAMES>,
    },
}

/// What a cell becomes ([`Cells::becomes`]).
enum To<F> {
    Free,
    Retained(F),
    /// With the frame that is retained in it.
    Released,
}

/// A free cell, which [`Cells::retain`] fills: the next one to be used.
pub(super) struct Vacant<const FRAMES: usize>(Index<FRAMES>);

impl<const FRAMES: usize> Vacant<FRAMES> {
    pub(super) const fn number(&self) -> Index<FRAMES> {
        self.0
    }
}

/// `FRAMES` cells and their two lists.
pub(super) struct Cells<F, const FRAMES: usize> {
    cells: [Cell<F, FRAMES>; FRAMES],
    /// How many were used, those before the others.
    used: Length<FRAMES>,
    /// The first of the free ones that were used.
    free: Next<FRAMES>,
    released: Line<FRAMES>,
    /// How many hold a frame: it is asked for each unit that comes and for each that leaves.
    kept: Length<FRAMES>,
}

impl<F, const FRAMES: usize> Cells<F, FRAMES> {
    pub(super) const EMPTY: Self = Self {
        cells: [const { Cell::Fresh }; FRAMES],
        used: Length::ZERO,
        free: Next::Nothing,
        released: Line::Empty,
        kept: Length::ZERO,
    };

    /// How many frames lie here.
    pub(super) fn kept(&self) -> Length<FRAMES> {
        #[cfg(test)]
        self.check();
        self.kept
    }

    /// Whether a released frame waits to leave.
    pub(super) const fn releases(&self) -> bool {
        matches!(self.released, Line::Of { .. })
    }

    /// A free cell; `None`: each holds a frame.
    pub(super) fn vacant(&self) -> Option<Vacant<FRAMES>> {
        match self.free {
            Next::Cell(place) => Some(Vacant(place.at())),
            Next::Nothing => Index::new(self.used.get()).ok().map(Vacant),
        }
    }

    /// `frame` lies in the cell `vacant`, of its agreement's window.
    pub(super) fn retain(&mut self, Vacant(at): Vacant<FRAMES>, frame: F) {
        drop(self.becomes(at, To::Retained(frame)));
    }

    /// The frame retained in `at` is released, behind those that were before it.
    pub(super) fn release(&mut self, at: Index<FRAMES>) {
        drop(self.becomes(at, To::Released));
    }

    /// The frame that was released first, taken out.
    pub(super) fn pop_released(&mut self) -> Option<F> {
        let Line::Of { first, .. } = self.released else {
            return None;
        };
        self.becomes(first.at(), To::Free)
    }

    /// Every frame, taken out: the released in their order, and then those that are retained.
    pub(super) fn drain(&mut self) -> impl Iterator<Item = F> + '_ {
        let mut retained = Index::every();
        core::iter::from_fn(move || {
            self.pop_released().or_else(|| {
                retained.find_map(|at: Index<FRAMES>| {
                    matches!(at.entry(&self.cells), Cell::Retained(_))
                        .then(|| self.becomes(at, To::Free))?
                })
            })
        })
    }

    /// The cells' end: the frames that lay in them.
    pub(super) fn into_frames(self) -> [Option<F>; FRAMES] {
        self.cells.map(|cell| match cell {
            Cell::Fresh | Cell::Free(_) => None,
            Cell::Retained(frame) | Cell::Released(frame, _) => Some(frame),
        })
    }

    /// The cell at `at` becomes `to`: off its list and on the one that it is of from here on. The frame that lay
    /// there, if it leaves. Nothing else writes a cell or a list.
    ///
    /// What leaves a list is its first: a free cell by [`Vacant`], a released one by [`Self::pop_released`]. So a
    /// cell needs no link to the one before it.
    ///
    /// Each of its callers names what the cell becomes, and has the rest of it left out.
    #[inline(always)]
    fn becomes(&mut self, at: Index<FRAMES>, to: To<F>) -> Option<F> {
        let cell = at.slot(&mut self.cells);
        if let (To::Released, Cell::Fresh | Cell::Free(_) | Cell::Released(..)) = (&to, &*cell) {
            // A window's slots name cells that are retained in it: `retain` gave it the number, and it gives each
            // slot out once.
            return None;
        }
        let was = match core::mem::replace(cell, Cell::Fresh) {
            Cell::Fresh => {
                self.used = self.used.increment();
                None
            }
            Cell::Free(next) => {
                self.free = next;
                None
            }
            Cell::Retained(frame) => Some(frame),
            Cell::Released(frame, next) => {
                self.released = match (self.released, next) {
                    (Line::Of { last, .. }, Next::Cell(first)) => Line::Of { first, last },
                    (Line::Of { .. } | Line::Empty, _) => Line::Empty,
                };
                Some(frame)
            }
        };
        let place = Place::of(at);
        match (to, was) {
            (To::Free, was) => {
                *cell = Cell::Free(self.free);
                self.free = Next::Cell(place);
                self.kept = self.kept.decrement();
                was
            }
            (To::Retained(frame), was) => {
                *cell = Cell::Retained(frame);
                self.kept = self.kept.increment();
                was
            }
            (To::Released, Some(frame)) => {
                *cell = Cell::Released(frame, Next::Nothing);
                self.released = match self.released {
                    Line::Empty => Line::Of {
                        first: place,
                        last: place,
                    },
                    Line::Of { first, last } => {
                        if let Cell::Released(_, next) = last.at().slot(&mut self.cells) {
                            *next = Next::Cell(place);
                        }
                        Line::Of { first, last: place }
                    }
                };
                None
            }
            (To::Released, None) => None,
        }
    }

    /// Each cell is on the list of what it is, once, and the counts are what the cells say.
    #[cfg(test)]
    fn check(&self) {
        let used = self.used.get();
        let is = |what: fn(&Cell<F, FRAMES>) -> bool| {
            let cells = self.cells.iter().enumerate();
            let mut at: std::vec::Vec<_> = cells
                .filter_map(|(at, cell)| what(cell).then_some(at))
                .collect();
            at.sort_unstable();
            at
        };
        let walk = |mut at: Next<FRAMES>| {
            let mut seen = std::vec::Vec::new();
            while let Next::Cell(place) = at {
                assert!(seen.len() < FRAMES, "a list has no end");
                seen.push(place.at().get());
                at = match place.at().entry(&self.cells) {
                    Cell::Free(next) | Cell::Released(_, next) => *next,
                    Cell::Fresh | Cell::Retained(_) => panic!("a list names it"),
                };
            }
            let last = seen.last().copied();
            seen.sort_unstable();
            (seen, last)
        };
        assert_eq!(
            is(|cell| matches!(cell, Cell::Fresh)),
            std::vec::Vec::from_iter(used..FRAMES)
        );
        assert_eq!(is(|cell| matches!(cell, Cell::Free(_))), walk(self.free).0);
        let (first, last) = match self.released {
            Line::Empty => (Next::Nothing, None),
            Line::Of { first, last } => (Next::Cell(first), Some(last.at().get())),
        };
        assert_eq!(
            (is(|cell| matches!(cell, Cell::Released(..))), last),
            walk(first)
        );
        let kept = is(|cell| matches!(cell, Cell::Retained(_) | Cell::Released(..)));
        assert_eq!(self.kept.get(), kept.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, vec::Vec};

    /// Every order of seven steps over three cells: a frame comes, the one retained in a cell is released, one
    /// leaves, or all begin to leave, of which one does. By a model that keeps each frame's cell each frame leaves once, in the
    /// order of the releases, and behind each step each cell is on the list of what it is.
    #[test]
    fn every_order_of_steps_keeps_each_cell_on_its_list() {
        let mut orders = 0_u32;
        for order in 0..6_u32.pow(7) {
            let mut cells = Cells::<u32, 3>::EMPTY;
            let mut retained: [Option<u32>; 3] = [None; 3];
            let mut released = VecDeque::new();
            let steps = (0..7).map(|at| order / 6_u32.pow(at) % 6);
            for (frame, step) in (1..).zip(steps) {
                match step {
                    0 => match cells.vacant() {
                        Some(vacant) => {
                            let at = vacant.number().get();
                            assert_eq!(retained[at], None);
                            retained[at] = Some(frame);
                            cells.retain(vacant, frame);
                        }
                        None => assert_eq!(cells.kept().get(), 3),
                    },
                    // Of a cell without a frame that is retained nothing is released.
                    at @ 1..=3 => {
                        let at = at as usize - 1;
                        released.extend(retained[at].take());
                        cells.release(Index::residue(at));
                    }
                    4 => assert_eq!(cells.pop_released(), released.pop_front()),
                    _ => {
                        let next = released.pop_front();
                        let next = next.or_else(|| retained.iter_mut().find_map(Option::take));
                        assert_eq!(cells.drain().next(), next);
                    }
                }
                let kept = retained.iter().flatten().count() + released.len();
                assert_eq!(cells.kept().get(), kept);
                assert_eq!(cells.releases(), !released.is_empty());
            }
            let left: Vec<_> = released
                .into_iter()
                .chain(retained.into_iter().flatten())
                .collect();
            assert!(cells.drain().eq(left));
            orders += 1;
        }
        assert_eq!(orders, 279_936);
    }
}
