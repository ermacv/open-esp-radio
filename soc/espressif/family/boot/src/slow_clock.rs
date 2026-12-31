//! A slow clock's rate as the boot measures it: the crystal's cycles a
//! timer group counts over a number of the slow clock's cycles. The chip
//! counts; this module holds what the count says and how it ends.

use core::num::NonZeroU32;
use oer_protocols_host_link_line::text;
use oer_protocols_host_link_wire::Text;

use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::Hertz;

/// A slow clock's measured rate: `crystal_cycles` of the crystal counted
/// over `slow_cycles` of the slow clock, and the rate they give.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlowClockRate {
    slow_cycles: NonZeroU32,
    crystal_cycles: NonZeroU32,
    rate: Hertz,
}

/// The two counts of one measurement, each a number of its counter's field: they are of two clocks,
/// and each is given by its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Counted<const SLOW: u32, const CRYSTAL: u32> {
    /// The cycles of the slow clock that the count ran over.
    pub slow: U32<SLOW>,
    /// The crystal's, counted meanwhile.
    pub crystal: U32<CRYSTAL>,
}

impl SlowClockRate {
    /// The rate the count says against a crystal at `crystal`, rounded
    /// down: the crystal's rate times the slow cycles over the crystal
    /// cycles counted.
    /// Refused ([`SlowClockFailure::NoCount`]) when the
    /// counter counted no crystal cycle or no slow cycle was asked, and
    /// ([`SlowClockFailure::RateOutOfRange`]) when the rate is below one
    /// hertz or above [`u32::MAX`].
    pub const fn counted<const SLOW: u32, const CRYSTAL: u32>(
        crystal: Hertz,
        cycles: Counted<SLOW, CRYSTAL>,
    ) -> Result<Self, SlowClockFailure> {
        let (Some(slow_cycles), Some(crystal_cycles)) = (
            NonZeroU32::new(cycles.slow.get()),
            NonZeroU32::new(cycles.crystal.get()),
        ) else {
            return Err(SlowClockFailure::NoCount);
        };
        // Two 32-bit factors: the product fits 64 bits.
        let product = (crystal.get() as u64).wrapping_mul(slow_cycles.get() as u64);
        let Some(hertz) = product.checked_div(crystal_cycles.get() as u64) else {
            return Err(SlowClockFailure::NoCount);
        };
        // A rate that fits 32 bits has a zero upper half.
        let [a, b, c, d, 0, 0, 0, 0] = hertz.to_le_bytes() else {
            return Err(SlowClockFailure::RateOutOfRange);
        };
        match Hertz::new(u32::from_le_bytes([a, b, c, d])) {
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

/// The bootstrap left no rate of the slow clock that a watchdog's hold, or whatever else counts by
/// it, can be made of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoSlowClock;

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
    pub fn reason(self) -> Text {
        match self {
            Self::Timeout => text!("slow-clock-timeout"),
            Self::NoCount => text!("slow-clock-no-count"),
            Self::RateOutOfRange => text!("slow-clock-rate-out-of-range"),
        }
    }
}
