//! The core's one space of numbers: every socket, command, neighbor
//! request, echo reply and DHCP message of a brand takes the next number of
//! one counter, which the brand carries from one core to the next.
//!
//! A number is unique for its brand's life, so a handle whose number is no
//! longer its place's names nothing.

/// A number of the core's counter: only [`Serials::next`] gives one.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Serial(u64);

/// The counter: the last number it gave, or, before its first, a value no
/// number is made of until the counter has given 2^64.
#[derive(Debug, Eq, PartialEq)]
pub struct Serials(u64);

impl Serials {
    /// A brand's counter before its first number.
    pub(crate) const fn new() -> Self {
        Self(0)
    }

    /// The next number. The counter wraps after 2^64 numbers, which no
    /// brand's life reaches.
    #[optimize(speed)] pub(crate) const fn next(&mut self) -> Serial {
        self.0 = self.0.wrapping_add(1);
        Serial(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_counter_gives_each_number_once() {
        let mut serials = Serials::new();
        let (first, second) = (serials.next(), serials.next());
        assert!(second > first);
        assert!(serials.next() > second);
    }

    /// Two counters from their start give the same numbers: a core's
    /// first number is its brand's first.
    #[test]
    fn a_new_counter_starts_at_its_first_number() {
        let (mut one, mut other) = (Serials::new(), Serials::new());
        assert_eq!(one.next(), other.next());
        assert_eq!(one, other);
    }
}
