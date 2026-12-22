//! A slow clock's rate as the boot measures it: the crystal's cycles a
//! timer group counts over a number of the slow clock's cycles. The chip
//! counts; this module holds what the count says and how it ends.

use core::num::NonZeroU32;

use oer_portable_values_bounded::bits::U32;

/// A frequency in hertz.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Hertz(NonZeroU32);

impl Hertz {
    /// `hertz` cycles a second; `None` for zero.
    pub const fn new(hertz: u32) -> Option<Self> {
        match NonZeroU32::new(hertz) {
            Some(hertz) => Some(Self(hertz)),
            None => None,
        }
    }

    /// The cycles a second.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// A slow clock's measured rate: `crystal_cycles` of the crystal counted
/// over `slow_cycles` of the slow clock, and the rate they give.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlowClockRate {
    slow_cycles: NonZeroU32,
    crystal_cycles: NonZeroU32,
    rate: Hertz,
}

impl SlowClockRate {
    /// The rate the count says against a crystal at `crystal`, rounded
    /// down: the crystal's rate times the slow cycles over the crystal
    /// cycles counted, each count a number of its counter's field.
    /// Refused ([`SlowClockFailure::NoCount`]) when the
    /// counter counted no crystal cycle or no slow cycle was asked, and
    /// ([`SlowClockFailure::RateOutOfRange`]) when the rate is below one
    /// hertz or above [`u32::MAX`].
    pub const fn counted<const SLOW: u32, const CRYSTAL: u32>(
        crystal: Hertz,
        slow_cycles: U32<SLOW>,
        crystal_cycles: U32<CRYSTAL>,
    ) -> Result<Self, SlowClockFailure> {
        let (Some(slow_cycles), Some(crystal_cycles)) = (
            NonZeroU32::new(slow_cycles.get()),
            NonZeroU32::new(crystal_cycles.get()),
        ) else {
            return Err(SlowClockFailure::NoCount);
        };
        // Two 32-bit factors: the product fits 64 bits.
        let product = (crystal.get() as u64).wrapping_mul(slow_cycles.get() as u64);
        let Some(hertz) = product.checked_div(crystal_cycles.get() as u64) else {
            return Err(SlowClockFailure::NoCount);
        };
        if hertz > u32::MAX as u64 {
            return Err(SlowClockFailure::RateOutOfRange);
        }
        match Hertz::new(hertz as u32) {
            Some(rate) => Ok(Self {
                slow_cycles,
                crystal_cycles,
                rate,
            }),
            None => Err(SlowClockFailure::RateOutOfRange),
        }
    }

    /// The slow cycles the count ran over.
    pub const fn slow_cycles(self) -> u32 {
        self.slow_cycles.get()
    }

    /// The crystal cycles counted.
    pub const fn crystal_cycles(self) -> u32 {
        self.crystal_cycles.get()
    }

    /// The slow clock's rate.
    pub const fn rate(self) -> Hertz {
        self.rate
    }
}

/// Why a measurement of the slow clock ended without its rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlowClockFailure {
    /// The counter's own timeout ended the count: the slow clock did not
    /// run its cycles within the crystal cycles the timeout allows.
    Timeout,
    /// The count ended ready with no crystal cycle counted.
    NoCount,
    /// The count gives a rate below one hertz or above [`u32::MAX`].
    RateOutOfRange,
}

impl SlowClockFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Timeout => "slow-clock-timeout",
            Self::NoCount => "slow-clock-no-count",
            Self::RateOutOfRange => "slow-clock-rate-out-of-range",
        }
    }
}
