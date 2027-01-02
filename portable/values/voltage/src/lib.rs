//! A voltage, and the voltages a device runs at.

#![no_std]
#![forbid(unsafe_code)]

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

#[cfg(test)]
mod tests {
    use super::*;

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
