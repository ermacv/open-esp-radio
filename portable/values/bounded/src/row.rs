//! A table that is not empty, whose length is not in its type.

use core::iter::once;
use core::num::NonZeroUsize;

use crate::Index;

/// A table of one entry at least, lent for `'a`, of the same type whatever its
/// length: code over it is built once for tables of all sizes.
///
/// It is read by a [`RowIndex`], which it gives with an entry. The index is
/// reduced below the length where it is used, so there is always an entry and
/// nothing to refuse: whoever gives an index out keeps to one table.
#[derive(Debug)]
pub struct Row<'a, T> {
    first: &'a mut T,
    rest: &'a mut [T],
}

/// The place of an entry in a [`Row`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RowIndex(usize);

impl<'a, T> Row<'a, T> {
    /// Over `table`. An empty one refuses to build:
    ///
    /// ```compile_fail,E0277
    /// let mut table = [0_u8; 0];
    /// let row = oer_portable_values_bounded::Row::new(&mut table);
    /// ```
    ///
    /// ```
    /// let mut table = [0_u8; 1];
    /// let row = oer_portable_values_bounded::Row::new(&mut table);
    /// ```
    pub fn new<const N: usize>(table: &'a mut [T; N]) -> Self
    where
        Entries<N>: Filled<N>,
    {
        let (first, rest) = Entries::<N>::first_and_rest(table);
        Self { first, rest }
    }

    /// How many entries there are.
    #[must_use]
    #[optimize(speed)] pub const fn len(&self) -> NonZeroUsize {
        // The first and `rest`, whose octets are less than the address space.
        NonZeroUsize::MIN.saturating_add(self.rest.len())
    }

    /// The entry at `index`.
    #[must_use]
    #[optimize(speed)] pub fn entry(&self, index: RowIndex) -> &T {
        match index.behind_first(self.len()) {
            Some(at) => self.rest.get(at).unwrap_or(self.first),
            None => self.first,
        }
    }

    /// The entry at `index`, to change.
    #[optimize(speed)] pub fn slot(&mut self, index: RowIndex) -> &mut T {
        match index.behind_first(self.len()) {
            Some(at) => self.rest.get_mut(at).unwrap_or(self.first),
            None => self.first,
        }
    }

    /// The entries at `one` and at `other`, to change both: `None` where they are the same.
    pub fn two(&mut self, one: RowIndex, other: RowIndex) -> Option<[&mut T; 2]> {
        let length = self.len();
        match (one.behind_first(length), other.behind_first(length)) {
            (None, None) => None,
            (None, Some(other)) => Some([self.first, self.rest.get_mut(other)?]),
            (Some(one), None) => Some([self.rest.get_mut(one)?, self.first]),
            (Some(one), Some(other)) => self.rest.get_disjoint_mut([one, other]).ok(),
        }
    }

    /// The index of the entry `at` places from the first, if there are so many.
    #[must_use]
    #[optimize(speed)] pub fn index(&self, at: usize) -> Option<RowIndex> {
        (at < self.len().get()).then_some(RowIndex(at))
    }

    /// How many entries lie before the one at `index`.
    #[must_use]
    #[optimize(speed)] pub fn before(&self, index: RowIndex) -> usize {
        index.0 % self.len()
    }

    /// Every entry, in order.
    #[optimize(speed)] pub fn iter(&self) -> impl Iterator<Item = &T> {
        once(&*self.first).chain(&*self.rest)
    }

    /// Every entry, in order, to change.
    #[optimize(speed)] pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        once(&mut *self.first).chain(&mut *self.rest)
    }

    /// Every entry with its index, in order.
    #[optimize(speed)] pub fn indexed(&self) -> impl Iterator<Item = (RowIndex, &T)> {
        (0..).map(RowIndex).zip(self.iter())
    }

    /// Every entry with its index, in order, to change.
    pub fn indexed_mut(&mut self) -> impl Iterator<Item = (RowIndex, &mut T)> {
        (0..).map(RowIndex).zip(self.iter_mut())
    }
}

impl RowIndex {
    /// The place `at` of some table.
    pub(crate) const fn of(at: usize) -> Self {
        Self(at)
    }

    /// The index in a table of `N` entries: the way back from [`Index::erased`].
    ///
    /// **It proves nothing of the table.** An index of another table reads some entry of this
    /// one, reduced below its length, and no word is said of it. So whoever gives one out keeps
    /// beside it what tells its table and its use: a brand in the type, which no other table has,
    /// or a serial that the entry holds too and that is compared before the entry is believed.
    ///
    /// ```
    /// use oer_portable_values_bounded::Index;
    /// let index = Index::<4>::constant::<2>();
    /// assert_eq!(index.erased().within::<4>(), index);
    /// assert_eq!(index.erased().within::<2>(), Index::constant::<0>());
    /// ```
    ///
    /// A table without an entry refuses to build:
    ///
    /// ```compile_fail,E0080
    /// let index = oer_portable_values_bounded::Index::<4>::FIRST.erased();
    /// let nowhere = index.within::<0>();
    /// # let _ = nowhere;
    /// ```
    #[must_use]
    #[optimize(speed)] pub fn within<const N: usize>(self) -> Index<N> {
        Index::residue(self.0)
    }

    /// Below `length`: `None` for the first, or the place behind it.
    #[optimize(speed)] fn behind_first(self, length: NonZeroUsize) -> Option<usize> {
        (self.0 % length).checked_sub(1)
    }
}

/// The number of a table's entries, as a type.
#[derive(Debug)]
pub enum Entries<const N: usize> {}

/// That a table of `N` entries is not empty, for 1 to 64 of them: known of the
/// type, so nothing asks for the first entry.
#[diagnostic::on_unimplemented(message = "a row has 1 to 64 entries, not {N}")]
pub trait Filled<const N: usize> {
    /// The first entry of `table` and the others.
    fn first_and_rest<T>(table: &mut [T; N]) -> (&mut T, &mut [T]);
}

macro_rules! filled {
    ($($length:literal)*) => {$(
        impl Filled<$length> for Entries<$length> {
            fn first_and_rest<T>(table: &mut [T; $length]) -> (&mut T, &mut [T]) {
                let [first, rest @ ..] = table;
                (first, rest)
            }
        }
    )*};
}

filled! {
    1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16
    17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32
    33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48
    49 50 51 52 53 54 55 56 57 58 59 60 61 62 63 64
}

#[cfg(test)]
mod tests {
    use super::Row;

    #[test]
    fn every_index_reads_its_entry() {
        let mut table = [3, 5, 7];
        let mut row = Row::new(&mut table);
        assert_eq!(row.len().get(), 3);
        assert!(row.iter().eq(&[3, 5, 7]));
        for (at, (index, entry)) in row.indexed().enumerate() {
            assert!(core::ptr::eq(row.entry(index), entry));
            assert_eq!(row.index(at), Some(index));
            assert_eq!(row.before(index), at);
        }
        assert_eq!(row.index(3), None);
        let [_, second, _] = [(); 3].map({
            let mut all = row.indexed();
            move |()| all.next().unwrap().0
        });
        *row.slot(second) = 6;
        for (_, entry) in row.indexed_mut() {
            *entry += 1;
        }
        for entry in row.iter_mut() {
            *entry += 1;
        }
        assert_eq!(table, [5, 8, 9]);
    }

    /// An index of a longer row reads some entry of this one.
    #[test]
    fn an_index_of_another_row_reads_an_entry() {
        let mut long = [0; 7];
        let long = Row::new(&mut long);
        let mut short = [1, 2, 3];
        let mut short = Row::new(&mut short);
        for (at, (index, _)) in long.indexed().enumerate() {
            assert_eq!(*short.entry(index), 1 + at % 3);
            assert_eq!(*short.slot(index), 1 + at % 3);
        }
        let mut one = [9];
        let one = Row::new(&mut one);
        assert!(long.indexed().all(|(index, _)| *one.entry(index) == 9));
    }

    /// Two entries are changed at once, whichever of them is the first, and one is not lent twice.
    #[test]
    fn two_entries_are_changed_together() {
        let mut table = [1, 2, 3];
        let mut row = Row::new(&mut table);
        let mut all = row.indexed().map(|(index, _)| index);
        let [first, second, third] = [(); 3].map(|()| all.next().unwrap());
        drop(all);
        for (one, other) in [(first, third), (third, second), (second, first)] {
            let [one, other] = row.two(one, other).unwrap();
            core::mem::swap(one, other);
        }
        for same in [first, third] {
            assert!(row.two(same, same).is_none());
        }
        assert_eq!(table, [1, 3, 2]);
    }
}
