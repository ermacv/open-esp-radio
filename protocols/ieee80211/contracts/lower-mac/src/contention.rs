//! A category's contention for one start: its AIFSN and a
//! backoff drawn for the start.
//!
//! The hardware counts a backoff down; it does not draw one. So the
//! standard's mechanism (IEEE Std 802.11-2020, 10.23.2.2) is the engine's:
//! the window's exponent of each category is its state, moved at each
//! settlement, and the count is drawn from it at each start, of a source the
//! turn lends. The port is given the count with the AIFSN and keeps
//! neither. The category's TXOP limit is the engine's, in the link's set:
//! it bounds what a chain holds, chosen before the port sees it.

use core::marker::PhantomData;
use oer_portable_time_values::{Monotonic, NonZeroDomainDuration};

use oer_portable_values_bounded::bits::{U8, U16};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;

use crate::{Ieee80211Capabilities, SupportedEdca};

/// The exponent of a category's contention window (CW = 2^e − 1), between
/// the set's ECWmin and ECWmax, so at most `K`'s largest.
pub struct WindowExponent<K> {
    exponent: U8<4>,
    brand: PhantomData<fn() -> K>,
}

impl<K> Clone for WindowExponent<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for WindowExponent<K> {}
impl<K> PartialEq for WindowExponent<K> {
    fn eq(&self, other: &Self) -> bool {
        self.exponent == other.exponent
    }
}
impl<K> Eq for WindowExponent<K> {}
impl<K> core::fmt::Debug for WindowExponent<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("WindowExponent")
            .field(&self.exponent)
            .finish()
    }
}

impl<K> WindowExponent<K> {
    const fn of(exponent: U8<4>) -> Self {
        Self {
            exponent,
            brand: PhantomData,
        }
    }

    /// The exponent.
    pub const fn get(self) -> U8<4> {
        self.exponent
    }
}

/// One random word, of the source a turn lends: a draw takes the bits its
/// window needs from it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BackoffDraw(pub u32);

/// The source of the draws: one word a start.
pub trait BackoffSource {
    /// The next word.
    fn draw(&mut self) -> BackoffDraw;
}

/// A backoff count in slots, below 2^(ECWmax of `K`'s largest).
pub struct Backoff<K> {
    slots: U16<15>,
    brand: PhantomData<fn() -> K>,
}

impl<K> Clone for Backoff<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for Backoff<K> {}
impl<K> PartialEq for Backoff<K> {
    fn eq(&self, other: &Self) -> bool {
        self.slots == other.slots
    }
}
impl<K> Eq for Backoff<K> {}
impl<K> core::fmt::Debug for Backoff<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Backoff").field(&self.slots).finish()
    }
}

impl<K> Backoff<K> {
    /// The count drawn from `word` in the window of `exponent`: its low
    /// `exponent` bits, uniform in 0..=CW (IEEE Std 802.11-2020, 10.23.2.2).
    pub const fn draw(exponent: WindowExponent<K>, word: BackoffDraw) -> Self {
        // The exponent is at most 15: the mask keeps at most 15 bits, and
        // the field of 15 bits holds them all.
        let mask = (1_u32 << exponent.exponent.get()).wrapping_sub(1);
        let slots = U16::<15>::field_u32::<0>(word.0 & mask);
        Self {
            slots,
            brand: PhantomData,
        }
    }

    /// None: the frame goes as soon as its AIFS has passed.
    const NONE: Self = Self {
        slots: U16::<15>::field_u32::<0>(0),
        brand: PhantomData,
    };

    /// The count in slots.
    pub const fn get(self) -> u16 {
        self.slots.get()
    }
}

impl<K: Ieee80211Capabilities> Backoff<K> {
    /// The count as a field of `WIDTH` bits holds it. A field narrower
    /// than `K`'s largest window does not build: every count fits.
    pub const fn field<const WIDTH: u32>(self) -> U16<WIDTH> {
        const {
            if K::CAPS.edca_max_cw_exponent.get() as u32 > WIDTH {
                panic!("the backoff field is narrower than the capabilities' largest window");
            }
        }
        // The count is below 2^(K's largest exponent) <= 2^WIDTH: taking
        // the field's bits keeps it whole.
        U16::<WIDTH>::field::<0>(self.slots.get())
    }
}

/// A category's contention for one start: what the device writes. The
/// category's TXOP limit stays in the link's EDCA set, the engine's: no
/// device reads it.
pub struct Contention<K> {
    /// The AIFSN: the slots after SIFS the category waits.
    pub aifsn: U8<4>,
    /// The backoff drawn for this start.
    pub backoff: Backoff<K>,
}

impl<K> Contention<K> {
    /// A beacon's ([`TxContender::Beacon`](crate::TxContender::Beacon)): one slot after SIFS, which
    /// is a PIFS, and no backoff.
    pub const BEACON: Self = Self {
        aifsn: U8::<4>::constant::<1>(),
        backoff: Backoff::NONE,
    };
}

impl<K> Clone for Contention<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K> Copy for Contention<K> {}
impl<K> PartialEq for Contention<K> {
    fn eq(&self, other: &Self) -> bool {
        self.aifsn == other.aifsn && self.backoff == other.backoff
    }
}
impl<K> Eq for Contention<K> {}
impl<K> core::fmt::Debug for Contention<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Contention")
            .field("aifsn", &self.aifsn)
            .field("backoff", &self.backoff)
            .finish()
    }
}

impl<K: Ieee80211Capabilities> SupportedEdca<K> {
    /// The window of `category` after a success or a frame given up: its
    /// ECWmin (IEEE Std 802.11-2020, 10.23.2.2).
    pub const fn least(&self, category: WmmAccessCategory) -> WindowExponent<K> {
        WindowExponent::of(self.get().access_category(category).wmm.ecw_min)
    }

    /// The window of `category` after a failed transmission: one doubling
    /// of `exponent`, at most ECWmax (IEEE Std 802.11-2020, 10.23.2.2).
    pub const fn widened(
        &self,
        category: WmmAccessCategory,
        exponent: WindowExponent<K>,
    ) -> WindowExponent<K> {
        let largest = self.get().access_category(category).wmm.ecw_max;
        if exponent.exponent.get() >= largest.get() {
            WindowExponent::of(largest)
        } else {
            // Below ECWmax <= 15: one more is still a four-bit value.
            WindowExponent::of(U8::<4>::field::<0>(exponent.exponent.get().wrapping_add(1)))
        }
    }

    /// `exponent`, an exponent of another set, inside this set's bounds of
    /// `category`.
    pub const fn within(
        &self,
        category: WmmAccessCategory,
        exponent: WindowExponent<K>,
    ) -> WindowExponent<K> {
        let wmm = self.get().access_category(category).wmm;
        let value = exponent.exponent.get();
        if value < wmm.ecw_min.get() {
            WindowExponent::of(wmm.ecw_min)
        } else if value > wmm.ecw_max.get() {
            WindowExponent::of(wmm.ecw_max)
        } else {
            exponent
        }
    }

    /// The contention of `category` for one start: its AIFSN, with a
    /// backoff drawn from `word` in the window of `exponent`.
    pub const fn contention(
        &self,
        category: WmmAccessCategory,
        exponent: WindowExponent<K>,
        word: BackoffDraw,
    ) -> Contention<K> {
        let wmm = self.get().access_category(category).wmm;
        Contention {
            aifsn: wmm.aifsn,
            backoff: Backoff::draw(exponent, word),
        }
    }
}

/// The time a chain's frames have left to live as it starts, in TU
/// (1 024 µs): the largest remaining MSDU lifetime among its frames
/// (dot11EDCATableMSDULifetime, IEEE Std 802.11-2020, Annex C), rounded up
/// to a whole TU, at least one TU. A port whose hardware cuts a chain that
/// waits too long on its queue cuts it at this time; what it then hands
/// back is kept, and the engine drops what expired at the settlement.
///
/// Its bound is the largest lifetime a [`SupportedEdca`] admits, 500 TU:
/// a port checks its own field's width against
/// [`RemainingLifetime::MAX_TIME_UNITS`] at compile time.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RemainingLifetime {
    time_units: U16<9>,
}

impl RemainingLifetime {
    /// The largest remaining lifetime: the largest lifetime a
    /// [`SupportedEdca`] admits.
    pub const MAX_TIME_UNITS: u16 = 500;
    /// The microseconds of one TU, 2^10.
    const TIME_UNIT_MICROS: u64 = 1 << 10;
    const TIME_UNIT: NonZeroDomainDuration<Monotonic> =
        NonZeroDomainDuration::constant::<{ Self::TIME_UNIT_MICROS }>();
    /// The time in whole TU, 1..=[`MAX_TIME_UNITS`](Self::MAX_TIME_UNITS).
    pub const fn time_units(self) -> U16<9> {
        self.time_units
    }

    /// The time that covers `left`, of a frame whose time is its own and no category's: at least one
    /// TU, and at most [`Self::MAX_TIME_UNITS`], for no port has a word for more. One that is cut
    /// earlier for it comes back to the engine.
    pub fn covering(left: oer_portable_time_values::Duration) -> Self {
        let units = match left.covering(Self::TIME_UNIT) {
            0 => 1,
            whole @ 1..Self::MOST => whole,
            Self::MOST.. => Self::MOST,
        };
        Self {
            time_units: U16::<9>::field_u64::<0>(units),
        }
    }

    /// [`Self::MAX_TIME_UNITS`], as the microseconds are counted.
    const MOST: u64 = Self::MAX_TIME_UNITS as u64;

    /// The later of `self` and `other`.
    pub const fn max(self, other: Self) -> Self {
        if other.time_units.get() > self.time_units.get() {
            other
        } else {
            self
        }
    }
}

impl<K: Ieee80211Capabilities> SupportedEdca<K> {
    /// The remaining lifetime of an MSDU of `category` whose age is `age`:
    /// its lifetime less `age`, rounded up to a whole TU; less than one TU,
    /// an expired MSDU's included, is one TU.
    pub const fn remaining(
        &self,
        category: WmmAccessCategory,
        age: oer_portable_time_values::Duration,
    ) -> RemainingLifetime {
        let units = self
            .msdu_lifetime(category)
            .saturating_sub(age)
            .covering(RemainingLifetime::TIME_UNIT);
        let units = if units == 0 { 1 } else { units };
        // The set's lifetimes are at most 500 TU (`SupportedEdca::new`), so
        // `units <= 500 < 2^9`: taking the field's bits keeps it whole.
        RemainingLifetime {
            time_units: U16::<9>::field_u64::<0>(units),
        }
    }
}

const _: () = {
    if RemainingLifetime::MAX_TIME_UNITS as u64 * RemainingLifetime::TIME_UNIT_MICROS
        != crate::EdcaParameterSet::DEFAULT_MSDU_LIFETIME.as_micros()
    {
        panic!("the remaining lifetime's bound is the largest lifetime SupportedEdca admits");
    }
    if RemainingLifetime::MAX_TIME_UNITS >= 1 << 9 {
        panic!("the remaining lifetime's bound fits its nine bits");
    }
};

#[cfg(test)]
mod tests;
