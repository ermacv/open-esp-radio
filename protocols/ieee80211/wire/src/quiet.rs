//! The Quiet element, by which an access point has its network silent (IEEE Std 802.11-2024, 9.4.2.21,
//! 11.8.3).
//!
//! Received bytes reach this module; nothing here panics on them.

use core::num::NonZeroU8;

use crate::tsf::{BeaconInterval, NonZeroTimeUnits, Tbtt, TimeUnits, TsfDuration, TsfInstant};

oer_portable_values_wire::bitfield! {
    /// The element's body.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.21, Figure 9-364.
    struct QuietFields[6] (little) {
        count, with_count: {u8} = 0..8;
        period, with_period: {u8} = 8..16;
        duration, with_duration: {u16} = 16..32;
        offset, with_offset: {u16} = 32..48;
    }
}

/// When the intervals of one element begin and how long each lasts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Quiet {
    /// So many target beacon transmission times from its beacon on.
    count: NonZeroU8,
    /// So many beacon intervals lie between two; `None`: there is one.
    period: Option<NonZeroU8>,
    duration: NonZeroTimeUnits,
    /// So long behind the target beacon transmission time.
    offset: TimeUnits,
}

impl Quiet {
    /// That of the element's `body`, which may be longer than what is known of it. `None`: it is not whole,
    /// has a count of zero, which is reserved, or an interval without a length.
    pub fn of(body: &[u8]) -> Option<Self> {
        let fields = QuietFields::from_bytes(*body.first_chunk()?);
        Some(Self {
            count: NonZeroU8::new(fields.count())?,
            period: NonZeroU8::new(fields.period()),
            duration: NonZeroTimeUnits::new(TimeUnits::new(fields.duration()))?,
            offset: TimeUnits::new(fields.offset()),
        })
    }

    /// How long each interval lasts.
    pub const fn lasts(&self) -> TsfDuration {
        self.duration.span()
    }

    /// The time between the beginnings of two; `None`: there is one.
    pub fn every(&self, interval: BeaconInterval) -> Option<TsfDuration> {
        let periods = self.period?.get();
        interval.span().checked_mul(periods.into())
    }

    /// When the first begins that a beacon of the time `beacon` tells of, whose network's beacons go every
    /// `interval`. `None`: it lies past the end of time, or its offset is no less than a beacon interval, as
    /// it has to be.
    pub fn begins(&self, beacon: TsfInstant, interval: BeaconInterval) -> Option<TsfInstant> {
        if self.offset >= interval.units() {
            return None;
        }
        let tbtt = Tbtt::last(interval, beacon).and(self.count.get().into());
        tbtt.at(interval)?.checked_add(self.offset.span())
    }
}

#[cfg(test)]
mod tests;
