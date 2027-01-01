//! Powers on the decibel scale: one in whole dBm ([`Dbm`]), how far one lies from another
//! ([`Decibels`]), and a signal over the noise ([`Snr`]).

#![no_std]
#![forbid(unsafe_code)]

/// A power in dBm: decibels over one milliwatt, as a signed octet holds it.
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

    /// This power, a signal's, over that of the noise, wrapping as a signed octet does.
    #[optimize(speed)] pub const fn over(self, noise: Self) -> Snr {
        Snr(self.0.wrapping_sub(noise.0))
    }

    /// Whether this power is at most `margin` below `other`, or above it.
    pub fn within(self, margin: Decibels, other: Self) -> bool {
        i16::from(self.0) >= i16::from(other.0).saturating_sub(i16::from(margin.0))
    }
}

/// A signal over the noise, in dB, as a signed octet holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Snr(i8);

impl Snr {
    /// `db` dB.
    pub const fn new(db: i8) -> Self {
        Self(db)
    }

    /// The dB.
    pub const fn db(self) -> i8 {
        self.0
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
    use super::{Dbm, Decibels, Snr};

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
        assert_eq!(Dbm::new(-40).over(Dbm::new(-95)), Snr::new(55));
        assert_eq!(Dbm::new(-95).over(Dbm::new(-91)).db(), -4);
        assert_eq!(Dbm::new(i8::MAX).over(Dbm::new(i8::MIN)).db(), -1);
        assert!(Dbm::new(-40) > Dbm::new(-95));
    }
}
