//! Powers on the decibel scale the standard writes them in.

/// A power in dBm: decibels over one milliwatt, as a signed octet holds it
/// (IEEE Std 802.11-2020, 9.4.2.15, the Power Capability element's
/// Minimum and Maximum Transmit Power Capability).
///
/// A ratio between two powers is a dB value, not a power, and is no `Dbm`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Dbm(i8);

impl Dbm {
    /// `dbm` dBm.
    pub const fn new(dbm: i8) -> Self {
        Self(dbm)
    }

    /// The dBm.
    pub const fn get(self) -> i8 {
        self.0
    }

    /// This power over `floor`, in dB, wrapping as a signed octet does.
    pub const fn over(self, floor: Self) -> i8 {
        self.0.wrapping_sub(floor.0)
    }

    /// Whether this power is at most `margin` below `other`, or above it.
    pub fn within(self, margin: Decibels, other: Self) -> bool {
        i16::from(self.0) >= i16::from(other.0).saturating_sub(i16::from(margin.0))
    }
}

/// How far one power lies from another, in dB.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Decibels(u8);

impl Decibels {
    /// `decibels` dB.
    pub const fn new(decibels: u8) -> Self {
        Self(decibels)
    }
}

#[cfg(test)]
mod tests {
    use super::{Dbm, Decibels};

    #[test]
    fn a_power_is_within_a_margin_of_a_stronger_one_and_of_each_weaker() {
        let strongest = Dbm::new(-40);
        for (power, within) in [(-46, true), (-47, false), (-30, true), (i8::MIN, false)] {
            assert_eq!(Dbm::new(power).within(Decibels::new(6), strongest), within);
        }
        // Nothing is too far below for the widest margin.
        assert!(Dbm::new(i8::MIN).within(Decibels::new(u8::MAX), Dbm::new(i8::MAX)));
    }

    #[test]
    fn a_power_is_its_dbm_and_its_distance_from_a_floor_is_in_db() {
        assert_eq!(Dbm::new(-40).get(), -40);
        assert_eq!(Dbm::new(-40).over(Dbm::new(-95)), 55);
        assert_eq!(Dbm::new(i8::MAX).over(Dbm::new(i8::MIN)), -1);
        assert!(Dbm::new(-40) > Dbm::new(-95));
    }
}
