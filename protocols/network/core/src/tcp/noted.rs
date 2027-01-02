//! The places of a table, and which of them have something to send: the two are one thing here. A place is changed through
//! [`Changed`] alone, and as that ends the place is asked and its note and their number follow. Nobody writes a note, so
//! none can part from its place.
//!
//! A note says that something is there, and not that it may go: a closed window, a neighbor that is not known and what
//! waits for more text are asked where the segment is cut.

use core::num::NonZeroUsize;
use core::ops::{Deref, DerefMut};

use oer_portable_values_bounded::{Entries, Filled, Row, RowIndex};

/// Whether something is there to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Has {
    Nothing,
    Something,
}

/// What can say whether it has something to send.
pub(super) trait Sender {
    /// [`Has::Nothing`]: certainly nothing would be cut from it as it is.
    fn has(&self) -> Has;
}

/// A place with its note.
#[derive(Debug)]
pub(super) struct Noted<P> {
    place: P,
    note: Has,
    changes: Changes,
}

/// How often a place was changed, wrapping. Who finds it as it was finds the place as it was: a grant of a segment goes
/// back to its place within a turn, and not after as many changes as the count has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Changes(u32);

impl<P> Noted<P> {
    /// `place`, which has nothing.
    #[inline(always)]
    pub(super) const fn empty(place: P) -> Self {
        Self {
            place,
            note: Has::Nothing,
            changes: Changes(0),
        }
    }
}

/// The places of a table.
#[derive(Debug)]
pub(super) struct Places<'t, P> {
    row: Row<'t, &'t mut Noted<P>>,
    /// How many notes say something.
    something: usize,
}

impl<'t, P: Sender> Places<'t, P> {
    /// Over `row`, whose places have nothing.
    pub(super) fn new<const N: usize>(row: &'t mut [&'t mut Noted<P>; N]) -> Self
    where
        Entries<N>: Filled<N>,
    {
        Self {
            row: Row::new(row),
            something: 0,
        }
    }

    pub(super) const fn len(&self) -> NonZeroUsize {
        self.row.len()
    }

    /// The index of the place `at` places from the first, if there are so many.
    pub(super) fn index(&self, at: usize) -> Option<RowIndex> {
        self.row.index(at)
    }

    /// How many lie before `index`.
    pub(super) fn before(&self, index: RowIndex) -> usize {
        self.row.before(index)
    }

    pub(super) fn entry(&self, index: RowIndex) -> &P {
        &self.row.entry(index).place
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &P> {
        self.row.iter().map(|noted| &noted.place)
    }

    pub(super) fn indexed(&self) -> impl Iterator<Item = (RowIndex, &P)> {
        self.row.indexed().map(|(at, noted)| (at, &noted.place))
    }

    /// The first that `is` says.
    pub(super) fn find(&self, mut is: impl FnMut(&P) -> bool) -> Option<RowIndex> {
        self.indexed()
            .find(|(_, place)| is(place))
            .map(|(at, _)| at)
    }

    /// Whether any has something.
    pub(super) const fn any(&self) -> Has {
        match self.something {
            0 => Has::Nothing,
            _ => Has::Something,
        }
    }

    /// Whether the one at `index` has.
    pub(super) fn has(&self, index: RowIndex) -> Has {
        self.row.entry(index).note
    }

    /// How often the one at `index` was changed.
    pub(super) fn changes(&self, index: RowIndex) -> Changes {
        self.row.entry(index).changes
    }

    /// The place at `index`, to change.
    pub(super) fn slot(&mut self, index: RowIndex) -> Changed<'_, P> {
        Changed {
            noted: self.row.slot(index),
            something: &mut self.something,
        }
    }

    /// Change each that `is` says, in order.
    pub(super) fn each(&mut self, is: impl Fn(&P) -> bool, mut change: impl FnMut(&mut P)) {
        for noted in self.row.iter_mut().filter(|noted| is(&noted.place)) {
            change(&mut Changed {
                noted,
                something: &mut self.something,
            });
        }
    }
}

/// A place while it is changed: its note follows as this ends.
pub(super) struct Changed<'a, P: Sender> {
    noted: &'a mut Noted<P>,
    something: &'a mut usize,
}

impl<P: Sender> Deref for Changed<'_, P> {
    type Target = P;

    fn deref(&self) -> &P {
        &self.noted.place
    }
}

impl<P: Sender> DerefMut for Changed<'_, P> {
    fn deref_mut(&mut self) -> &mut P {
        &mut self.noted.place
    }
}

impl<P: Sender> Drop for Changed<'_, P> {
    fn drop(&mut self) {
        let has = self.noted.place.has();
        match (self.noted.note, has) {
            (Has::Nothing, Has::Something) => *self.something = self.something.saturating_add(1),
            (Has::Something, Has::Nothing) => *self.something = self.something.saturating_sub(1),
            (Has::Nothing, Has::Nothing) | (Has::Something, Has::Something) => {}
        }
        self.noted.note = has;
        let Changes(changes) = self.noted.changes;
        self.noted.changes = Changes(changes.wrapping_add(1));
    }
}
