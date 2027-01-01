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
use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};

use super::{AffineSpscQueue, Leaves};

/// The cells of one value, in one of which it lies unless it is out.
struct Ways<'a, T> {
    home: AffineSpscQueue<&'a mut Seat<'a, T>, 1>,
    handed_in: AffineSpscQueue<&'a mut Seat<'a, T>, 1>,
}

/// A value with its ways home. It stays where it was made: what goes from hand to hand is the one
/// reference to it, a machine word.
struct Seat<'a, T> {
    value: T,
    ways: &'a Ways<'a, T>,
}

/// The cells of `N` values, and the values.
pub struct Lending<'a, T, const N: usize> {
    cells: [Ways<'a, T>; N],
    seats: [MaybeUninit<Seat<'a, T>>; N],
}

impl<T, const N: usize> Default for Lending<'_, T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, T, const N: usize> Lending<'a, T, N> {
    /// The cells, empty.
    pub const fn new() -> Self {
        Self {
            cells: [const {
                Ways {
                    home: AffineSpscQueue::new(),
                    handed_in: AffineSpscQueue::new(),
                }
            }; N],
            seats: [const { MaybeUninit::uninit() }; N],
        }
    }

    /// `values` at home, each in its cell, the one end that lends them, and the one that takes
    /// those handed in. It is filled once: the values out have its places for as long as it lives.
    pub fn of(&'a mut self, values: [T; N]) -> (Lender<'a, T, N>, HandedIn<'a, T, N>) {
        let Self { cells, seats } = self;
        let cells = &*cells;
        for ((ways, seat), value) in cells.iter().zip(seats).zip(values) {
            ways.home.publish_next(seat.write(Seat { value, ways }));
        }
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
    cells: &'a [Ways<'a, T>; N],
    // Moving the end is valid; sharing it between two lenders is not.
    _not_sync: PhantomData<Cell<()>>,
}

impl<'a, T, const N: usize> Lender<'a, T, N> {
    /// One of the values at home; `None` while all are out.
    pub fn lend(&mut self) -> Option<Lent<'a, T>> {
        self.cells.iter().find_map(|ways| {
            let seat = ways.home.try_receive(Leaves::Octets).ok()?;
            Some(Lent { seat })
        })
    }

    /// How many are at home, as this end sees them now.
    pub fn at_home(&self) -> usize {
        let home = |ways: &&Ways<'a, T>| !ways.home.is_empty();
        self.cells.iter().filter(home).count()
    }
}

/// The end that takes the values handed in, each out until it gives it back. Neither `Copy` nor
/// `Clone`.
pub struct HandedIn<'a, T, const N: usize> {
    cells: &'a [Ways<'a, T>; N],
    // Moving the end is valid; sharing it between two takers is not.
    _not_sync: PhantomData<Cell<()>>,
}

impl<'a, T, const N: usize> HandedIn<'a, T, N> {
    /// One of the values handed in; `None` while none is.
    pub fn take(&mut self) -> Option<Lent<'a, T>> {
        self.cells.iter().find_map(|ways| {
            let seat = ways.handed_in.try_receive(Leaves::Octets).ok()?;
            Some(Lent { seat })
        })
    }

    /// Whether none is, as this end sees them now.
    #[optimize(speed)] pub fn is_empty(&self) -> bool {
        self.cells.iter().all(|ways| ways.handed_in.is_empty())
    }
}

/// A value out, with its ways home, in one machine word. Let go, it is lost to its lender for good.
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
    seat: &'a mut Seat<'a, T>,
}

impl<T> Lent<'_, T> {
    /// Back to its own cell, which is empty since it left. It cannot refuse.
    pub fn give_back(self) {
        let ways = self.seat.ways;
        ways.home.publish_next(self.seat);
    }

    /// To the end that takes those handed in, and out of there still: by its second cell, which is empty
    /// since the value left it, or was never filled. It cannot refuse.
    pub fn hand_in(self) {
        let ways = self.seat.ways;
        ways.handed_in.publish_next(self.seat);
    }
}

impl<T> Deref for Lent<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.seat.value
    }
}

impl<T> DerefMut for Lent<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.seat.value
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for Lent<'_, T> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_tuple("Lent")
            .field(&self.seat.value)
            .finish()
    }
}

#[cfg(all(test, not(feature = "loom")))]
mod tests;
