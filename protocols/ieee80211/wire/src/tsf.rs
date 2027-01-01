//! Timing Synchronization Function time on air (IEEE 802.11-2024 11.1.3):
//! the clock domain of a BSS's TSF, the Timestamp field beacons and probe
//! responses carry, and the time unit beacon intervals and timeouts count in.

use core::num::{NonZeroU16, NonZeroU64};

use oer_portable_time_values::{DomainDuration, DomainInstant, NonZeroDomainDuration};

/// The clock domain of IEEE 802.11 Timing Synchronization Functions:
/// microseconds of a BSS's TSF (IEEE Std 802.11-2024 11.1.3), the protocol
/// time beacons carry and target beacon transmission times, DTIMs and TWT
/// service periods are scheduled in.
pub enum Ieee80211Tsf {}

/// An instant of a TSF, without the interface whose TSF it is.
pub type TsfInstant = DomainInstant<Ieee80211Tsf>;

/// A span of a TSF: beacon intervals, TBTT leads and TWT periods.
pub type TsfDuration = DomainDuration<Ieee80211Tsf>;

/// One time unit (TU) in microseconds.
///
/// SOURCE: IEEE Std 802.11-2024, 3.1 (definition of "time unit (TU)":
/// 1024 µs).
const MICROS_PER_TIME_UNIT: u64 = 1024;

/// A count of time units (TU, 1024 µs) in a 16-bit field: a Beacon Interval
/// (IEEE Std 802.11-2024 9.4.1.3) or a Block Ack Timeout Value (9.4.1.14).
/// The field says how long, not on which clock: its reader names the
/// domain of the span it takes ([`Self::span`]).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TimeUnits(u16);

impl TimeUnits {
    /// No time.
    pub const ZERO: Self = Self(0);

    /// `units` time units.
    pub const fn new(units: u16) -> Self {
        Self(units)
    }

    /// The count of time units.
    pub const fn get(self) -> u16 {
        self.0
    }

    /// One time unit, in the domain `D`.
    pub const fn one<D>() -> NonZeroDomainDuration<D> {
        NonZeroDomainDuration::constant::<MICROS_PER_TIME_UNIT>()
    }

    /// The span of the domain `D` these units last: every count fits, as
    /// `u16::MAX * 1024` is below `2^26`.
    #[optimize(speed)] pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_micros((self.0 as u64).wrapping_mul(MICROS_PER_TIME_UNIT))
    }
}

/// A count of time units that is no zero.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NonZeroTimeUnits(NonZeroU16);

impl NonZeroTimeUnits {
    /// `units` time units; `None` when they are zero.
    pub const fn new(units: TimeUnits) -> Option<Self> {
        match NonZeroU16::new(units.get()) {
            Some(units) => Some(Self(units)),
            None => None,
        }
    }

    /// `UNITS` time units; zero does not build.
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits;
    /// let _ = NonZeroTimeUnits::constant::<0>();
    /// ```
    pub const fn constant<const UNITS: u16>() -> Self {
        const {
            match Self::new(TimeUnits::new(UNITS)) {
                Some(units) => units,
                None => panic!("these time units are not zero"),
            }
        }
    }

    /// The count.
    pub const fn get(self) -> TimeUnits {
        TimeUnits::new(self.0.get())
    }

    /// The span of the domain `D` these units last ([`TimeUnits::span`]).
    pub const fn span<D>(self) -> DomainDuration<D> {
        self.get().span()
    }
}

/// The interval between an access point's target beacon transmission times:
/// at least one time unit (IEEE Std 802.11-2024, 9.4.1.3 and 11.1.3.2).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BeaconInterval(NonZeroU16);

impl BeaconInterval {
    /// The interval of `units`; `None` when they are zero.
    pub const fn new(units: TimeUnits) -> Option<Self> {
        match NonZeroU16::new(units.get()) {
            Some(units) => Some(Self(units)),
            None => None,
        }
    }

    /// The interval in time units.
    pub const fn units(self) -> TimeUnits {
        TimeUnits::new(self.0.get())
    }

    /// The interval in microseconds.
    pub const fn micros(self) -> NonZeroU64 {
        // The product is below 2^26: it does not saturate.
        MICROS.saturating_mul(match NonZeroU64::new(self.0.get() as u64) {
            Some(units) => units,
            None => NonZeroU64::MIN,
        })
    }

    /// How long a station of `listens` may sleep: so many of these intervals.
    pub fn listened<D>(self, listens: crate::management::ListenInterval) -> DomainDuration<D> {
        // The product is below 2^42: it does not saturate.
        DomainDuration::from_micros(self.micros().get().saturating_mul(listens.get().into()))
    }

    /// The interval as a span of the domain `D`: the TSF's, or that of a
    /// clock the target beacon transmission times are followed on.
    pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_micros(self.micros().get())
    }

    /// How many intervals reach over `span`: none over no time.
    pub fn covering<D>(self, span: DomainDuration<D>) -> u64 {
        span.covering(NonZeroDomainDuration::from_micros(self.micros()))
    }
}

/// [`MICROS_PER_TIME_UNIT`] as a factor.
const MICROS: NonZeroU64 = match NonZeroU64::new(MICROS_PER_TIME_UNIT) {
    Some(micros) => micros,
    None => panic!("a time unit is not zero"),
};

/// A count of time units in the 32-bit Timeout Interval Value of an
/// association comeback time (IEEE Std 802.11-2024 9.4.2.47, Timeout
/// Interval Type 3): how long the access point asks the station to wait.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ComebackTime(u32);

impl ComebackTime {
    /// `units` time units.
    pub const fn new(units: u32) -> Self {
        Self(units)
    }

    /// The least time that covers `span`, and never none: a zero asks for
    /// nothing. The longest a field holds, for a longer one.
    pub fn covering<D>(span: DomainDuration<D>) -> Self {
        let units = span.covering(NonZeroDomainDuration::from_micros(MICROS));
        Self(u32::try_from(units).unwrap_or(u32::MAX).max(1))
    }

    /// The count of time units.
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The span of the domain `D` the comeback lasts: every count fits, as
    /// `u32::MAX * 1024` is below `2^42`.
    pub const fn span<D>(self) -> DomainDuration<D> {
        DomainDuration::from_micros((self.0 as u64).wrapping_mul(MICROS_PER_TIME_UNIT))
    }
}

/// The Timestamp field's octet count.
pub const TIMESTAMP_LEN: usize = 8;

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.1.10 (Timestamp field): the
    /// sender's TSF timer in microseconds when the frame's first data
    /// symbol reached the antenna.
    pub struct TimestampField[8] (little) {
        micros, with_micros: {u64} = 0..64;
    }
}

impl TimestampField {
    /// The TSF instant the field names.
    pub const fn instant(self) -> TsfInstant {
        TsfInstant::from_micros(self.micros())
    }

    /// The field naming `at`.
    pub const fn of(at: TsfInstant) -> Self {
        Self::from_bytes([0; TIMESTAMP_LEN]).with_micros(at.as_micros())
    }
}

/// The number of a target beacon transmission time: so many beacon intervals lie between the TSF's
/// zero, which is the first one, and it (IEEE Std 802.11-2024, 11.1.3.2).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Tbtt(u64);

impl Tbtt {
    /// The TSF's zero.
    pub const FIRST: Self = Self(0);

    /// The last one of `interval` that is not behind `tsf`.
    pub fn last(interval: BeaconInterval, tsf: TsfInstant) -> Self {
        Self(tsf.periods(NonZeroDomainDuration::from_micros(interval.micros())))
    }

    /// The first one of `interval` that is not before `tsf`.
    pub fn not_before(interval: BeaconInterval, tsf: TsfInstant) -> Self {
        let last = Self::last(interval, tsf);
        match last.at(interval) {
            Some(at) if at < tsf => last.next(),
            Some(_) | None => last,
        }
    }

    /// How many lie between `earlier` and it; none when it is not behind.
    pub const fn behind(self, earlier: Self) -> u64 {
        self.0.saturating_sub(earlier.0)
    }

    /// The one behind it; past the last that has a number, itself.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// The one that lies `intervals` behind it; past the last that has a number, that.
    #[must_use]
    pub const fn and(self, intervals: u64) -> Self {
        Self(self.0.saturating_add(intervals))
    }

    /// When it is, by beacons of `interval`; `None` past the end of time.
    pub fn at(self, interval: BeaconInterval) -> Option<TsfInstant> {
        TsfInstant::EPOCH.checked_add(interval.span().checked_mul(self.0)?)
    }

    /// Its place in a row of `every`, the first one's being zero.
    pub(crate) fn within(self, every: core::num::NonZeroU8) -> u8 {
        let place = self.0 % core::num::NonZeroU64::from(every);
        oer_portable_values_bounded::bits::U8::<8>::field_u64::<0>(place).get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_unit_is_1024_microseconds_of_the_readers_domain() {
        enum Station {}
        assert_eq!(TimeUnits::new(1).span::<Ieee80211Tsf>().as_micros(), 1024);
        assert_eq!(TimeUnits::new(100).span::<Station>().as_micros(), 102_400);
        assert_eq!(
            TimeUnits::new(u16::MAX).span::<Station>().as_micros(),
            u64::from(u16::MAX) * 1024
        );
        assert_eq!(TimeUnits::ZERO.get(), 0);
        assert_eq!(
            ComebackTime::new(u32::MAX).span::<Station>().as_micros(),
            u64::from(u32::MAX) * 1024
        );
        assert_eq!(ComebackTime::new(3).get(), 3);
    }

    #[test]
    fn a_comeback_covers_its_span_and_is_never_none() {
        for (span, units) in [
            (0, 1),
            (1, 1),
            (1_024, 1),
            (1_025, 2),
            (1_024_000, 1_000),
            (u64::MAX, u32::MAX),
        ] {
            assert_eq!(
                ComebackTime::covering(TsfDuration::from_micros(span)),
                ComebackTime::new(units)
            );
        }
    }

    /// The intervals over a span are rounded up, to the end of time.
    #[test]
    fn a_beacon_interval_covers_a_span_and_is_never_zero() {
        assert_eq!(BeaconInterval::new(TimeUnits::ZERO), None);
        let covering = |units, span| {
            BeaconInterval::new(TimeUnits::new(units))
                .unwrap()
                .covering(TsfDuration::from_micros(span))
        };
        let longest = u64::from(u16::MAX) * 1_024;
        for (units, span, expected) in [
            (1, 0, 0),
            (1, 1, 1),
            (1, 1_024, 1),
            (1, 1_025, 2),
            (100, 102_400, 1),
            (100, 102_401, 2),
            (u16::MAX, longest, 1),
            (u16::MAX, longest + 1, 2),
            (1, u64::MAX, 1 << 54),
        ] {
            assert_eq!(covering(units, span), expected, "{units} over {span}");
        }
        let interval = BeaconInterval::new(TimeUnits::new(100)).unwrap();
        assert_eq!(interval.span::<Ieee80211Tsf>().as_micros(), 102_400);
    }

    /// The target times are whole intervals from the zero, up to the end of time.
    #[test]
    fn a_target_time_is_a_whole_count_of_intervals() {
        let interval = BeaconInterval::new(TimeUnits::new(100)).unwrap();
        let last = |tsf| Tbtt::last(interval, TsfInstant::from_micros(tsf));
        assert_eq!(last(102_399), Tbtt::FIRST);
        assert_eq!(last(102_400), Tbtt::FIRST.next());
        for tsf in [0, 102_400, 1_024_000] {
            assert_eq!(last(tsf).at(interval), Some(TsfInstant::from_micros(tsf)));
        }
        assert_eq!(last(u64::MAX).next().at(interval), None);
        let first = |tsf| Tbtt::not_before(interval, TsfInstant::from_micros(tsf));
        assert_eq!(first(0), Tbtt::FIRST);
        assert_eq!([1, 102_400].map(first), [Tbtt::FIRST.next(); 2]);
        assert_eq!(first(102_401).behind(Tbtt::FIRST), 2);
        assert_eq!(Tbtt::FIRST.behind(first(1)), 0);
    }

    #[test]
    fn the_timestamp_field_round_trips_little_endian() {
        let field = [0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01];
        let timestamp = TimestampField::from_bytes(field).instant();
        assert_eq!(timestamp.as_micros(), 0x0102_0304_0506_0708);
        assert_eq!(TimestampField::of(timestamp).to_bytes(), field);
    }
}
