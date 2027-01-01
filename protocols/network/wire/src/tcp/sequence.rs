//! Sequence numbers: a circle of 2^32, on which "before" has a meaning only
//! between numbers less than half of it apart.
//!
//! SOURCE: RFC 9293, 3.4 (Sequence Numbers); RFC 7323, 2.3 and 5.2 for the
//! half.

use oer_portable_values_bounded::Length;

/// The number of an octet of a stream, or of its SYN or FIN.
///
/// It has no order of its own, as three numbers may each come before the
/// next: [`Self::to`] says where one lies from another.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SequenceNumber(u32);

impl SequenceNumber {
    /// The number `value`.
    #[must_use]
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The number `span` past this one, on the circle.
    #[must_use]
    #[optimize(speed)] pub const fn plus(self, span: Span) -> Self {
        Self(self.0.wrapping_add(span.0))
    }

    /// The number before this one, on the circle.
    #[must_use]
    pub const fn before(self) -> Self {
        Self(self.0.wrapping_sub(1))
    }

    /// Where `other` lies from here.
    #[must_use]
    #[optimize(speed)] pub const fn to(self, other: Self) -> Way {
        match Span::new(other.0.wrapping_sub(self.0)) {
            Ok(span) => Way::Ahead(span),
            Err(SpanTooLong) => Way::Behind,
        }
    }
}

/// Where a sequence number lies from another one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Way {
    /// At it or past it, by so much.
    Ahead(Span),
    /// Before it, or so far that nothing can be said: half the circle.
    Behind,
}

/// A stretch of sequence numbers, less than half of the circle.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Span(u32);

impl Span {
    /// None.
    pub const ZERO: Self = Self(0);
    /// One: what a SYN or a FIN takes.
    pub const ONE: Self = Self(1);
    /// The longest.
    pub const MAX: Self = Self(0x7FFF_FFFF);

    /// `numbers` of them.
    ///
    /// # Errors
    /// [`SpanTooLong`]: past [`Self::MAX`].
    pub const fn new(numbers: u32) -> Result<Self, SpanTooLong> {
        if numbers > Self::MAX.0 {
            return Err(SpanTooLong);
        }
        Ok(Self(numbers))
    }

    /// The numbers `octets` take, or [`Self::MAX`] if they are more: what a
    /// reader goes on to cut to its window anyway.
    #[must_use]
    #[optimize(speed)] pub fn up_to(octets: usize) -> Self {
        u32::try_from(octets).map_or(Self::MAX, |numbers| Self(numbers).min(Self::MAX))
    }

    /// The numbers `octets` take. No store of `MAX` octets reaches half of
    /// the circle, or it does not build.
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_network_wire::tcp::Span;
    /// let _ = Span::of(oer_portable_values_bounded::Length::<0x8000_0000>::ZERO);
    /// ```
    #[must_use]
    pub const fn of<const MAX: usize>(octets: Length<MAX>) -> Self {
        const {
            if MAX > Self::MAX.0 as usize {
                panic!("a store is less than half of the sequence numbers");
            }
        }
        Self(octets.to_u32())
    }

    /// How many octets take them.
    #[must_use]
    pub const fn octets(self) -> usize {
        self.0 as usize
    }

    /// How many.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// This and `more` behind it.
    ///
    /// # Errors
    /// [`SpanTooLong`]: past [`Self::MAX`].
    #[optimize(speed)] pub const fn and(self, more: Self) -> Result<Self, SpanTooLong> {
        // Two halves of the circle do not pass the integer.
        Self::new(self.0.wrapping_add(more.0))
    }

    /// This and `more` behind it, or [`Self::MAX`] if they are more: for the parts of one
    /// flight or window, which is never longer.
    #[must_use]
    #[optimize(speed)] pub const fn saturating_and(self, more: Self) -> Self {
        match self.and(more) {
            Ok(both) => both,
            Err(SpanTooLong) => Self::MAX,
        }
    }

    /// Half of it, rounded down.
    #[must_use]
    #[optimize(speed)] pub const fn half(self) -> Self {
        Self(self.0 >> 1)
    }

    /// What is left of this past its first `part`, none if `part` is longer.
    #[must_use]
    #[optimize(speed)] pub const fn less(self, part: Self) -> Self {
        Self(self.0.saturating_sub(part.0))
    }
}

/// Half of the circle or more: no order could be told over it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpanTooLong;

#[cfg(test)]
mod tests {
    use super::*;

    const fn span(numbers: u32) -> Span {
        match Span::new(numbers) {
            Ok(span) => span,
            Err(SpanTooLong) => panic!("a span of the test"),
        }
    }

    /// RFC 7323, 5.2: s < t if 0 < (t - s) < 2^31, in 32-bit arithmetic,
    /// around the circle's seam and its far side.
    #[test]
    fn a_number_is_ahead_by_less_than_half_of_the_circle() {
        for start in [0, 1, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFF0, 0xFFFF_FFFF] {
            let from = SequenceNumber::new(start);
            for numbers in [0, 1, 0x0F, 0x10, 0x11, 0x7FFF_FFFE, 0x7FFF_FFFF] {
                let to = from.plus(span(numbers));
                assert_eq!(from.to(to), Way::Ahead(span(numbers)));
                let back = if numbers == 0 {
                    Way::Ahead(Span::ZERO)
                } else {
                    Way::Behind
                };
                assert_eq!(to.to(from), back);
            }
            let far = SequenceNumber::new(start.wrapping_add(0x8000_0000));
            assert_eq!((from.to(far), far.to(from)), (Way::Behind, Way::Behind));
        }
    }

    #[test]
    fn a_span_is_never_half_of_the_circle() {
        assert_eq!(Span::new(0x8000_0000), Err(SpanTooLong));
        assert_eq!(Span::MAX.and(Span::ONE), Err(SpanTooLong));
        assert_eq!(Span::MAX.and(Span::MAX), Err(SpanTooLong));
        assert_eq!(span(3).and(span(4)), Ok(span(7)));
        assert_eq!(
            (span(7).less(span(3)), span(3).less(span(7))),
            (span(4), Span::ZERO)
        );
        assert_eq!(Span::of(Length::<8>::constant::<5>()), span(5));
        assert_eq!(Span::up_to(5), span(5));
        assert_eq!(Span::up_to(0x7FFF_FFFF), Span::MAX);
        assert_eq!(Span::up_to(0x8000_0000), Span::MAX);
        assert_eq!(Span::up_to(usize::MAX), Span::MAX);
        assert_eq!(span(5).octets(), 5);
    }
}
