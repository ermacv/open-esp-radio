//! The window: what a peer may send, and how its field says it.
//!
//! SOURCE: RFC 9293, 3.1 (Window); RFC 7323, 2.2 and 2.3 (Window Scale).

use super::sequence::Span;

/// The window field as it lies in a header, not scaled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WindowField(u16);

impl WindowField {
    /// The field `value`.
    #[must_use]
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// The field.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }

    /// The window it says under `scale`. A SYN's is never scaled (RFC 7323,
    /// 2.2): it is read under [`WindowScale::NONE`].
    #[must_use]
    pub const fn window(self, scale: WindowScale) -> Window {
        Window((self.0 as u32) << scale.0)
    }
}

/// A window in octets, at most one of 65 535 under the largest scale: 1 GiB,
/// less than half of the sequence numbers.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Window(u32);

impl Window {
    /// Closed.
    pub const CLOSED: Self = Self(0);

    /// `octets`, or the largest window if that is less.
    #[must_use]
    #[optimize(speed)] pub fn at_most(octets: usize) -> Self {
        const MOST: u32 = (u16::MAX as u32) << WindowScale::MAX.0;
        Self(u32::try_from(octets).map_or(MOST, |octets| octets.min(MOST)))
    }

    /// Its octets.
    #[must_use]
    pub const fn octets(self) -> u32 {
        self.0
    }

    /// The numbers it spans: less than half of the circle, as the largest
    /// window is.
    #[must_use]
    #[optimize(speed)] pub const fn span(self) -> Span {
        match Span::new(self.0) {
            Ok(span) => span,
            Err(_) => Span::MAX,
        }
    }

    /// The field that says this window under `scale`, and never more than
    /// it: what the scale cannot say is left off.
    #[must_use]
    #[optimize(speed)] pub fn field(self, scale: WindowScale) -> WindowField {
        WindowField(u16::try_from(self.0 >> scale.0).unwrap_or(u16::MAX))
    }
}

/// The exponent of the scale a window field is read under.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WindowScale(u8);

impl WindowScale {
    /// The field is the window.
    pub const NONE: Self = Self(0);
    /// SOURCE: RFC 7323, 2.3: "the shift count MUST be limited to 14".
    pub const MAX: Self = Self(14);

    /// The scale a peer's option says: past 14, 14 (RFC 7323, 2.3).
    #[must_use]
    pub const fn of_option(shift: u8) -> Self {
        if shift > Self::MAX.0 {
            return Self::MAX;
        }
        Self(shift)
    }

    /// The least scale under which a field can say `window`.
    #[must_use]
    pub const fn covering(window: Window) -> Self {
        let mut scale = Self::NONE;
        while scale.0 < Self::MAX.0 && window.0 >> scale.0 > u16::MAX as u32 {
            scale = Self(scale.0.wrapping_add(1));
        }
        scale
    }

    /// The exponent.
    #[must_use]
    pub const fn shift(self) -> u8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_past_the_largest_is_the_largest() {
        assert_eq!(WindowScale::of_option(14), WindowScale::MAX);
        assert_eq!(WindowScale::of_option(15), WindowScale::MAX);
        assert_eq!(WindowScale::of_option(255), WindowScale::MAX);
        assert_eq!(WindowScale::of_option(3).shift(), 3);
    }

    /// What a peer reads is the window or less, by less than one step of the
    /// scale, wherever the scale can say it at all.
    #[test]
    fn a_field_never_says_more_than_the_window() {
        for shift in 0..=14 {
            let scale = WindowScale::of_option(shift);
            for octets in [0, 1, 1460, 65_535, 65_536, 262_144, 1 << 30, usize::MAX] {
                let window = Window::at_most(octets);
                let said = window.field(scale).window(scale);
                assert!(said <= window);
                assert_eq!(window.span().get(), window.octets());
                let step = 1 << shift;
                let most = u32::from(u16::MAX) << shift;
                assert!(said.octets() == most || window.octets() - said.octets() < step);
            }
        }
    }

    #[test]
    fn a_covering_scale_is_the_least_that_says_the_window() {
        for (octets, shift) in [(0, 0), (65_535, 0), (65_536, 1), (131_072, 2), (262_144, 3)] {
            let window = Window::at_most(octets);
            assert_eq!(WindowScale::covering(window).shift(), shift, "{octets}");
        }
        assert_eq!(
            WindowScale::covering(Window::at_most(usize::MAX)),
            WindowScale::MAX
        );
    }
}
