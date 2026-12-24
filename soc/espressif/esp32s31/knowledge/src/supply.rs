//! A voltage, the voltages a device runs at, and a distance between two regulators' codes.

use oer_portable_values_bounded::bits::U32;

/// A voltage in microvolts.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Microvolts(u32);

impl Microvolts {
    /// `count` microvolts.
    pub const fn new(count: u32) -> Self {
        Self(count)
    }

    /// `count` millivolts, held at the greatest a word holds.
    pub const fn from_millivolts(count: u32) -> Self {
        Self(count.saturating_mul(1_000))
    }

    /// The voltage in microvolts.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// The voltages a device runs at, both ends among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupplyRange {
    /// The least.
    pub least: Microvolts,
    /// The most.
    pub most: Microvolts,
}

impl SupplyRange {
    /// Whether the device runs at `voltage`.
    pub const fn holds(self, voltage: Microvolts) -> bool {
        self.least.0 <= voltage.0 && voltage.0 <= self.most.0
    }
}

/// How far the LP system's regulator code lies from the harts', in codes, as the chip's
/// maker measured it: the harts' less the LP system's, by the sign that the maker burns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CodeDistance(i8);

impl CodeDistance {
    /// `codes`, negated where `negative`.
    pub const fn new(negative: bool, codes: U32<4>) -> Self {
        // Four bits: at most 15, which an `i8` holds with either sign.
        let codes = codes.to_u8() as i8;
        Self(if negative {
            codes.wrapping_neg()
        } else {
            codes
        })
    }

    /// The codes with their sign.
    pub const fn codes(self) -> i8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_distance_has_the_sign_it_was_burnt_with() {
        assert_eq!(CodeDistance::new(false, U32::constant::<15>()).codes(), 15);
        assert_eq!(CodeDistance::new(true, U32::constant::<15>()).codes(), -15);
        assert_eq!(CodeDistance::new(true, U32::constant::<0>()).codes(), 0);
    }

    #[test]
    fn a_range_holds_both_its_ends_and_nothing_a_microvolt_past_them() {
        let range = SupplyRange {
            least: Microvolts::from_millivolts(1_620),
            most: Microvolts::from_millivolts(1_980),
        };
        for (microvolts, held) in [
            (1_619_999, false),
            (1_620_000, true),
            (1_980_000, true),
            (1_980_001, false),
        ] {
            assert_eq!(
                range.holds(Microvolts::new(microvolts)),
                held,
                "{microvolts}"
            );
        }
    }
}
