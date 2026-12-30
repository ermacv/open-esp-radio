//! Values that are lent out and come home: each has a cell of its own, which is empty as long as the
//! value is out, and goes with it as the way back. So giving one back answers nothing: there is no
//! queue to be full, and none that could be another's.
//!
//! The lending end is one context's. A value out is whoever's it was handed to, and gives itself back
//! from there. Which of those at home is lent is of no weight.
//!
//! Between the two there may be a third context, which hears of a value before its lender has it
//! again: a value is handed in to it by a second cell of its own ([`HandedIn`]), and it gives the value
//! back.
#![forbid(unsafe_code)]

use core::cell::Cell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};

use super::{AffineSpscQueue, Leaves};

/// The cells of one value, in one of which it lies unless it is out.
struct Ways<T> {
    home: AffineSpscQueue<T, 1>,
    handed_in: AffineSpscQueue<T, 1>,
}

/// The cells of `N` values.
pub struct Lending<T, const N: usize> {
    cells: [Ways<T>; N],
}

impl<T, const N: usize> Default for Lending<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> Lending<T, N> {
    /// The cells, empty.
    pub const fn new() -> Self {
        Self {
            cells: [const {
                Ways {
                    home: AffineSpscQueue::new(),
                    handed_in: AffineSpscQueue::new(),
                }
            }; N],
        }
    }

    /// `values` at home, each in its cell, the one end that lends them, and the one that takes
    /// those handed in. What came to earlier ends is dropped.
    pub fn of(&mut self, values: [T; N]) -> (Lender<'_, T, N>, HandedIn<'_, T, N>) {
        let cells = &*{
            for (cell, value) in self.cells.iter_mut().zip(values) {
                cell.handed_in.drain();
                cell.home.drain();
                cell.home.publish_next(value);
            }
            &mut self.cells
        };
        (
            Lender {
                cells,
                _not_sync: PhantomData,
            },
            HandedIn {
                cells,
                _not_sync: PhantomData,
            },
        )
    }
}

/// The end that lends the values at home. Neither `Copy` nor `Clone`.
pub struct Lender<'a, T, const N: usize> {
    cells: &'a [Ways<T>; N],
    // Moving the end is valid; sharing it between two lenders is not.
    _not_sync: PhantomData<Cell<()>>,
}

impl<'a, T, const N: usize> Lender<'a, T, N> {
    /// One of the values at home; `None` while all are out.
    pub fn lend(&mut self) -> Option<Lent<'a, T>> {
        self.cells.iter().find_map(|ways| {
            let value = ways.home.try_receive(Leaves::Octets).ok()?;
            Some(Lent { value, ways })
        })
    }

    /// How many are at home, as this end sees them now.
    pub fn at_home(&self) -> usize {
        let home = |ways: &&Ways<T>| !ways.home.is_empty();
        self.cells.iter().filter(home).count()
    }
}

/// The end that takes the values handed in, each out until it gives it back. Neither `Copy` nor
/// `Clone`.
pub struct HandedIn<'a, T, const N: usize> {
    cells: &'a [Ways<T>; N],
    // Moving the end is valid; sharing it between two takers is not.
    _not_sync: PhantomData<Cell<()>>,
}

impl<'a, T, const N: usize> HandedIn<'a, T, N> {
    /// One of the values handed in; `None` while none is.
    pub fn take(&mut self) -> Option<Lent<'a, T>> {
        self.cells.iter().find_map(|ways| {
            let value = ways.handed_in.try_receive(Leaves::Octets).ok()?;
            Some(Lent { value, ways })
        })
    }

    /// Whether none is, as this end sees them now.
    pub fn is_empty(&self) -> bool {
        self.cells.iter().all(|ways| ways.handed_in.is_empty())
    }
}

/// A value out, with its way home. Let go, it is lost to its lender until the cells are filled anew.
///
/// Its way home is taken once:
///
/// ```compile_fail,E0382
/// fn twice(lent: oer_portable_memory_hand_over::Lent<'_, u8>) {
///     lent.give_back();
///     lent.give_back();
/// }
/// ```
#[must_use = "a value that is not given back is lost to its lender"]
pub struct Lent<'a, T> {
    value: T,
    ways: &'a Ways<T>,
}

impl<T> Lent<'_, T> {
    /// Back to its own cell, which is empty since it left. It cannot refuse.
    pub fn give_back(self) {
        let Self { value, ways } = self;
        ways.home.publish_next(value);
    }

    /// To the end that takes those handed in, and out of there still: by its second cell, which is empty
    /// since the value left it, or was never filled. It cannot refuse.
    pub fn hand_in(self) {
        let Self { value, ways } = self;
        ways.handed_in.publish_next(value);
    }
}

impl<T> Deref for Lent<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Lent<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for Lent<'_, T> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.debug_tuple("Lent").field(&self.value).finish()
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
