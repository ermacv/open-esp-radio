//! PHY registration epochs of the neutral radio root.
//!
//! A registration result held apart from its hardware (for example the PHY
//! client set of a registered owner) is valid only while its epoch is the
//! current one of the route that lent the PHY. The counter lives in the HAL
//! radio root and travels with each route, so epochs never repeat across
//! route changes within one boot.

use core::num::NonZeroU32;

/// Identity of one PHY registration on the unique radio-PHY partition.
///
/// A registration issues a new epoch before it touches hardware. The epoch
/// stays current until another registration begins or the route returns the
/// PHY to the neutral radio root.
///
/// The value is 32 bits wide so that the registered PHY owners carrying it
/// keep their size; those owners live inside reviewed async stack frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRegistrationEpoch(NonZeroU32);

impl PhyRegistrationEpoch {
    /// Opaque epoch observation for retained fault diagnostics.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// The one owner's right over one PHY registration: [`begin`] gives it, and
/// it is neither `Clone` nor `Copy`, so only the owner that began the
/// registration (the PHY's one owner) holds it.
///
/// [`begin`]: crate::system::owner::PhyInitializationAccess::begin_registration
#[derive(Debug, Eq, PartialEq)]
pub struct PhyRegistrationGrant {
    epoch: PhyRegistrationEpoch,
}

impl PhyRegistrationGrant {
    pub(crate) const fn new(epoch: PhyRegistrationEpoch) -> Self {
        Self { epoch }
    }

    /// The registration this grant is the right over.
    pub const fn epoch(&self) -> PhyRegistrationEpoch {
        self.epoch
    }
}

/// Registration bookkeeping carried by the root and by the active route.
///
/// One word holds the last issued epoch in its low 31 bits and whether that
/// epoch is current in its top bit.
#[derive(Debug)]
pub(crate) struct PhyRegistration(u32);

impl PhyRegistration {
    const CURRENT: u32 = 1 << 31;
    const COUNTER: u32 = Self::CURRENT - 1;

    pub(crate) const fn new() -> Self {
        Self(0)
    }

    const fn issued(&self) -> u32 {
        self.0 & Self::COUNTER
    }

    pub(crate) fn begin(&mut self) -> PhyRegistrationEpoch {
        // Thirty-one bits: a full calibration a registration bounds how many a boot can have. The
        // wrap skips zero.
        let next = self.issued().wrapping_add(1) & Self::COUNTER;
        let issued = NonZeroU32::new(next).unwrap_or(NonZeroU32::MIN);
        self.0 = issued.get() | Self::CURRENT;
        PhyRegistrationEpoch(issued)
    }

    pub(crate) const fn current(&self) -> Option<PhyRegistrationEpoch> {
        if self.0 & Self::CURRENT == 0 {
            return None;
        }
        match NonZeroU32::new(self.issued()) {
            Some(epoch) => Some(PhyRegistrationEpoch(epoch)),
            None => None,
        }
    }

    pub(crate) const fn retired(self) -> Self {
        Self(self.issued())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_preserves_the_counter_and_wrap_skips_zero() {
        let mut registration = PhyRegistration::new();
        assert_eq!(registration.current(), None);
        let first = registration.begin();
        assert_eq!(first.get(), 1);
        assert_eq!(registration.current(), Some(first));
        let mut retired = registration.retired();
        assert_eq!(retired.current(), None);
        assert_eq!(retired.begin().get(), 2);
        let mut wrapping = PhyRegistration(PhyRegistration::CURRENT | PhyRegistration::COUNTER);
        let wrapped = wrapping.begin();
        assert_eq!(wrapped.get(), 1);
        assert_eq!(wrapping.current(), Some(wrapped));
    }
}
