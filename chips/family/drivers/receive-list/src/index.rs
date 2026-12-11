//! Checked positions in a list of `N` descriptors kept in ring order.

/// A position strictly below `N`. A list of no descriptor has none.
///
/// Made only by [`Index::checked`]:
///
/// ```compile_fail,E0423
/// use oer_chips_family_drivers_receive_list::Index;
/// let _made = Index::<4>(7);
/// ```
///
/// and a position of one list is not one of another:
///
/// ```compile_fail,E0308
/// use oer_chips_family_drivers_receive_list::Index;
/// fn four(_index: Index<4>) {}
/// fn eight(index: Index<8>) {
///     four(index);
/// }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Index<const N: usize>(usize);

impl<const N: usize> Index<N> {
    /// The position `index`, if it is below `N`.
    #[must_use]
    pub const fn checked(index: usize) -> Option<Self> {
        if index < N { Some(Self(index)) } else { None }
    }

    /// The position as a number below `N`.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }

    /// `amount` positions on, wrapping at `N`.
    #[must_use]
    pub const fn advance(self, amount: usize) -> Self {
        // An inhabited `Index` proves `N > 0`.
        let amount = match amount.checked_rem(N) {
            Some(amount) => amount,
            None => 0,
        };
        // `self.0 < N`, so `N - self.0` does not wrap.
        let remaining = N.wrapping_sub(self.0);
        Self(if amount >= remaining {
            amount.wrapping_sub(remaining)
        } else {
            self.0.wrapping_add(amount)
        })
    }

    /// The position before, wrapping at `N`.
    #[must_use]
    pub const fn previous(self) -> Self {
        Self(if self.0 == 0 {
            N.wrapping_sub(1)
        } else {
            self.0.wrapping_sub(1)
        })
    }

    /// How many positions on `end` lies, below `N`.
    #[must_use]
    pub const fn distance_to(self, end: Self) -> usize {
        if end.0 >= self.0 {
            end.0.wrapping_sub(self.0)
        } else {
            N.wrapping_sub(self.0).wrapping_add(end.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Index;

    #[test]
    fn positions_wrap_and_keep_their_distance() {
        assert_eq!(Index::<0>::checked(0), None);
        assert_eq!(Index::<16>::checked(16), None);
        for start in 0..16 {
            let index = Index::<16>::checked(start).unwrap();
            assert_eq!(index.previous().advance(1), index);
            for distance in 0..=40 {
                let end = index.advance(distance);
                assert_eq!(end.get(), (start + distance) % 16);
                assert_eq!(index.distance_to(end), distance % 16);
            }
        }
        let last = Index::<{ usize::MAX }>::checked(usize::MAX - 1).unwrap();
        assert_eq!(last.advance(2).get(), 1);
    }
}
