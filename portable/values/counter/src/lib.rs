#![no_std]
#![forbid(unsafe_code)]

//! What a free-running counter says: a reading, a span between two readings,
//! and a frequency.
//!
//! A counter `C` is a type its owner declares. It counts its own steps and no
//! microseconds: a span of it is a time only by its rate
//! (`oer-portable-time-values`'s `CounterRate`), and two counters' readings or
//! spans do not meet. A count crosses a function as one of these types; the bare
//! number is the counter's register, or a field of a record.

#[cfg(test)]
extern crate std;

use core::{cmp::Ordering, fmt, marker::PhantomData, num::NonZeroU32};

/// Where the counter `C` stood, as its low `W` bits: `u16`, `u32` or `u64`.
///
/// It wraps at that width, so a reading has no order and no epoch: of two
/// readings only the span between them says anything ([`since`]), and a span
/// that can be longer than the width is read at 64 bits.
///
/// [`since`]: Self::since
///
/// A reading goes where its counter goes. A counter that each hart has for
/// itself is a type that is not `Send`, and then neither are its readings:
///
/// ```compile_fail,E0277
/// use oer_portable_values_counter::Reading;
///
/// struct Hart(core::marker::PhantomData<*const ()>);
/// fn leaves<T: Send>(_: T) {}
/// leaves(Reading::<Hart>::new(7));
/// ```
///
/// Its spans leave:
///
/// ```
/// use oer_portable_values_counter::Reading;
///
/// struct Hart(core::marker::PhantomData<*const ()>);
/// fn leaves<T: Send>(_: T) {}
/// leaves(Reading::<Hart>::new(9).since(Reading::new(7)));
/// ```
///
/// A span is no reading:
///
/// ```compile_fail,E0599
/// use oer_portable_values_counter::Reading;
///
/// enum Counter {}
/// let begun = Reading::<Counter>::new(7);
/// let _ = Reading::<Counter>::new(9).since(begun).since(begun);
/// ```
#[repr(transparent)]
pub struct Reading<C, W = u32> {
    count: W,
    counter: PhantomData<C>,
}

/// A span of the counter `C` in its steps, `u16`, `u32` or `u64` of them.
///
/// Spans of two counters do not meet:
///
/// ```compile_fail,E0308
/// use oer_portable_values_counter::Ticks;
///
/// enum Fast {}
/// enum Slow {}
/// let _ = Ticks::<Fast>::new(7).saturating_add(Ticks::<Slow>::new(7));
/// ```
#[repr(transparent)]
pub struct Ticks<C, W = u32> {
    count: W,
    counter: PhantomData<fn() -> C>,
}

mod sealed {
    /// The widths a counter is read at.
    pub trait Width: Copy {
        const ZERO: Self;
        const MAX: Self;
    }
}

use sealed::Width;

impl<C, W: Width> Reading<C, W> {
    /// The counter's word.
    pub const fn new(count: W) -> Self {
        Self {
            count,
            counter: PhantomData,
        }
    }

    /// The counter's word, for a record or a cell that holds one.
    pub const fn count(self) -> W {
        self.count
    }
}

impl<C, W: Width> Ticks<C, W> {
    /// No step.
    pub const ZERO: Self = Self::new(W::ZERO);
    /// The longest span of this width.
    pub const MAX: Self = Self::new(W::MAX);

    /// `count` steps.
    pub const fn new(count: W) -> Self {
        Self {
            count,
            counter: PhantomData,
        }
    }

    /// The steps, for a record that carries them.
    pub const fn count(self) -> W {
        self.count
    }
}

macro_rules! width {
    ($width:ident) => {
        impl Width for $width {
            const ZERO: Self = 0;
            const MAX: Self = $width::MAX;
        }

        impl<C> Reading<C, $width> {
            /// The span from `earlier` to this: exact while it is shorter than
            /// the width, and the remainder over it otherwise.
            #[must_use]
            #[optimize(speed)] pub const fn since(self, earlier: Self) -> Ticks<C, $width> {
                Ticks::<C, $width>::new(self.count.wrapping_sub(earlier.count))
            }

            /// Where the counter stands `span` after this.
            #[must_use]
            pub const fn after(self, span: Ticks<C, $width>) -> Self {
                Self::new(self.count.wrapping_add(span.count))
            }
        }

        impl<C> Ticks<C, $width> {
            /// Whether it has no step.
            pub const fn is_zero(self) -> bool {
                self.count == 0
            }

            /// Whether it is at least as long as `other`, in a const item too.
            pub const fn reaches(self, other: Self) -> bool {
                self.count >= other.count
            }

            /// The sum, at most [`MAX`](Self::MAX).
            #[must_use]
            pub const fn saturating_add(self, other: Self) -> Self {
                Self::new(self.count.saturating_add(other.count))
            }

            /// The sum, which wraps: of a count that its reader subtracts.
            #[must_use]
            pub const fn wrapping_add(self, other: Self) -> Self {
                Self::new(self.count.wrapping_add(other.count))
            }

            /// The difference, or no step where `other` is longer.
            #[must_use]
            pub const fn saturating_sub(self, other: Self) -> Self {
                Self::new(self.count.saturating_sub(other.count))
            }

            /// `times` of it, at most [`MAX`](Self::MAX).
            #[must_use]
            pub const fn saturating_mul(self, times: $width) -> Self {
                Self::new(self.count.saturating_mul(times))
            }

            /// `times` of it, wrapping: where the product is known to fit.
            #[must_use]
            #[optimize(speed)] pub const fn wrapping_mul(self, times: $width) -> Self {
                Self::new(self.count.wrapping_mul(times))
            }

            /// How many whole spans of `other` lie in it, or `None` for a
            /// span without a step.
            pub const fn whole(self, other: Self) -> Option<$width> {
                self.count.checked_div(other.count)
            }
        }
    };
}

width!(u16);
width!(u32);
width!(u64);

/// The low and the high half of a 64-bit count.
const fn halves(count: u64) -> (u32, u32) {
    let [a, b, c, d, e, f, g, h] = count.to_le_bytes();
    (
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    )
}

impl<C> Reading<C, u64> {
    /// Its low 32 bits, as the counter read at that width.
    #[must_use]
    pub const fn low(self) -> Reading<C> {
        Reading::<C>::new(halves(self.count).0)
    }
}

impl<C> Ticks<C> {
    /// The same span at 64 bits.
    #[must_use]
    pub const fn wide(self) -> Ticks<C, u64> {
        Ticks::<C, u64>::new(self.count as u64)
    }
}

impl<C> Ticks<C, u64> {
    /// The same span at 32 bits, or `None` where it is longer: never its
    /// remainder told as the span.
    pub const fn narrow(self) -> Option<Ticks<C>> {
        match halves(self.count) {
            (low, 0) => Some(Ticks::<C>::new(low)),
            _ => None,
        }
    }
}

/// A span of the counter `C` with its sign: how far one of its readings lies
/// after another, or before it.
#[repr(transparent)]
pub struct SignedTicks<C> {
    count: i32,
    counter: PhantomData<fn() -> C>,
}

impl<C> SignedTicks<C> {
    /// `count` steps, below zero for before.
    pub const fn new(count: i32) -> Self {
        Self {
            count,
            counter: PhantomData,
        }
    }

    /// The steps, for a record that carries them.
    pub const fn count(self) -> i32 {
        self.count
    }
}

impl<C> Reading<C> {
    /// How far this lies after `reference`, or before it: the nearer way
    /// round the counter, so exact within half of its width.
    #[must_use]
    pub const fn from(self, reference: Self) -> SignedTicks<C> {
        SignedTicks::new(self.count.wrapping_sub(reference.count).cast_signed())
    }

    /// Where the counter stands `span` from this, whichever way.
    #[must_use]
    pub const fn offset(self, span: SignedTicks<C>) -> Self {
        Self::new(self.count.wrapping_add_signed(span.count))
    }
}

/// A frequency in hertz: nonzero.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Hertz(NonZeroU32);

impl Hertz {
    /// `hertz` cycles a second; `None` for zero.
    pub const fn new(hertz: u32) -> Option<Self> {
        match NonZeroU32::new(hertz) {
            Some(hertz) => Some(Self(hertz)),
            None => None,
        }
    }

    /// `HERTZ` cycles a second, checked where it is monomorphized.
    ///
    /// ```compile_fail,E0080
    /// let still = oer_portable_values_counter::Hertz::constant::<0>();
    /// # let _ = still;
    /// ```
    pub const fn constant<const HERTZ: u32>() -> Self {
        const {
            match Self::new(HERTZ) {
                Some(rate) => rate,
                None => panic!("a rate is nonzero"),
            }
        }
    }

    /// The cycles a second.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The rate behind a divider, rounded down; `None` where nothing is left
    /// of it.
    pub const fn divided(self, by: NonZeroU32) -> Option<Self> {
        match self.get().checked_div(by.get()) {
            Some(hertz) => Self::new(hertz),
            None => None,
        }
    }
}

macro_rules! plain {
    ($name:ident<C $(, $width:ident)?>, $field:ident) => {
        impl<C $(, $width: Copy)?> Clone for $name<C $(, $width)?> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<C $(, $width: Copy)?> Copy for $name<C $(, $width)?> {}

        impl<C $(, $width: PartialEq)?> PartialEq for $name<C $(, $width)?> {
            fn eq(&self, other: &Self) -> bool {
                self.$field == other.$field
            }
        }

        impl<C $(, $width: Eq)?> Eq for $name<C $(, $width)?> {}

        impl<C $(, $width: fmt::Debug)?> fmt::Debug for $name<C $(, $width)?> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter
                    .debug_tuple(stringify!($name))
                    .field(&self.$field)
                    .finish()
            }
        }
    };
}

plain!(Reading<C, W>, count);
plain!(Ticks<C, W>, count);
plain!(SignedTicks<C>, count);

impl<C, W: Default> Default for Ticks<C, W> {
    fn default() -> Self {
        Self {
            count: W::default(),
            counter: PhantomData,
        }
    }
}

impl<C, W: Ord> PartialOrd for Ticks<C, W> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<C, W: Ord> Ord for Ticks<C, W> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.count.cmp(&other.count)
    }
}

impl<C> PartialOrd for SignedTicks<C> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<C> Ord for SignedTicks<C> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.count.cmp(&other.count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    enum Counter {}

    #[test]
    fn a_span_goes_over_the_counter_s_wrap() {
        let begun = Reading::<Counter>::new(u32::MAX - 1);
        let ended = Reading::<Counter>::new(3);
        assert_eq!(ended.since(begun), Ticks::new(5));
        assert_eq!(begun.after(Ticks::new(5)), ended);
        assert_eq!(ended.from(begun), SignedTicks::new(5));
        assert_eq!(begun.from(ended), SignedTicks::new(-5));
        assert_eq!(ended.offset(SignedTicks::new(-5)), begun);
        let begun = Reading::<Counter, u64>::new(u64::MAX);
        assert_eq!(Reading::<Counter, u64>::new(1).since(begun), Ticks::new(2));
        assert_eq!(begun.low(), Reading::<Counter>::new(u32::MAX));
        let begun = Reading::<Counter, u16>::new(u16::MAX);
        assert_eq!(Reading::<Counter, u16>::new(2).since(begun), Ticks::new(3));
    }

    #[test]
    fn a_span_past_32_bits_is_never_told_as_its_remainder() {
        let past = Ticks::<Counter, u64>::new(1 << 32);
        assert_eq!(past.narrow(), None);
        assert_eq!(past.saturating_add(Ticks::new(7)).narrow(), None);
        assert_eq!(
            Ticks::<Counter, u64>::new(u64::from(u32::MAX)).narrow(),
            Some(Ticks::MAX)
        );
        assert_eq!(Ticks::<Counter>::MAX.wide().narrow(), Some(Ticks::MAX));
    }

    #[test]
    fn spans_add_and_count_one_another() {
        let one = Ticks::<Counter>::new(320);
        assert_eq!(one.saturating_mul(20), Ticks::new(6_400));
        assert_eq!(one.saturating_mul(u32::MAX), Ticks::MAX);
        assert_eq!(Ticks::<Counter>::new(6_719).whole(one), Some(20));
        assert_eq!(one.whole(Ticks::ZERO), None);
        assert_eq!(one.saturating_sub(Ticks::MAX), Ticks::ZERO);
        assert_eq!(Ticks::<Counter>::MAX.wrapping_add(one), Ticks::new(319));
        assert!(
            one.reaches(one)
                && !Ticks::<Counter>::ZERO.reaches(one)
                && Ticks::<Counter>::ZERO < one
        );
    }

    #[test]
    fn a_rate_behind_a_divider_is_rounded_down_and_never_zero() {
        let by = |divisor| NonZeroU32::new(divisor).unwrap();
        let crystal = Hertz::constant::<40_000_000>();
        assert_eq!(crystal.divided(by(3)), Hertz::new(13_333_333));
        assert_eq!(crystal.divided(by(40_000_001)), None);
        assert_eq!(Hertz::new(0), None);
    }
}
