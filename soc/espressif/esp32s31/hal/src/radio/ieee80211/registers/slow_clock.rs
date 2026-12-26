//! The MAC timer's update by the slow clock.

use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::Hertz;

use super::{MacPlacement, WifiRadioRegisters};

/// The slow clock's period as the MAC's word holds it: microseconds with twelve fractional bits,
/// in eighteen bits.
///
/// SOURCE: ESP-IDF 4d59230d `components/esp_coex/esp32s31/esp_coex_adapter.c:121-127` (the
/// calibration of nineteen fractional bits, less seven),
/// `components/soc/esp32s31/include/soc/soc_caps.h:648` (`SOC_WIFI_LIGHT_SLEEP_CLK_WIDTH`, twelve).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlowClockPeriod(U32<18>);

/// A microsecond of [`SlowClockPeriod`].
const MICROSECOND: u32 = 1 << 12;

impl SlowClockPeriod {
    /// MEASURE: what the word held before the change.
    pub const ZERO: Self = Self(U32::ZERO);

    /// The period of a slow clock that runs at `rate`, rounded down; none of one below 15 626 Hz,
    /// whose period the word does not hold.
    pub const fn of(rate: Hertz) -> Option<Self> {
        // A second in the word's steps is 4 096 000 000, which 32 bits hold.
        let Some(steps) = MICROSECOND.wrapping_mul(1_000_000).checked_div(rate.get()) else {
            return None;
        };
        match U32::new(steps) {
            Ok(steps) => Some(Self(steps)),
            Err(_) => None,
        }
    }
}

impl<M: MacPlacement, S> WifiRadioRegisters<M, S> {
    /// MEASURE: the period as the word holds it, and whether the update is on.
    pub fn measure_slow_clock(&self) -> (u32, bool) {
        let rtc = &self.power.rtc_timer_update;
        (
            rtc.read_slow_clock_calibration().value().get(),
            rtc.read_rtc_timer_update_control().lp_clock_sync_enable(),
        )
    }

    /// Start the MAC timer's update by the slow clock of `period`: the last
    /// two edges of `hal_init`'s direct tail.
    ///
    /// SOURCE: complete pinned `libpp.a[hal_tsf.o]::hal_timer_update_by_rtc`.
    pub fn start_timer_update_by_slow_clock(&mut self, period: SlowClockPeriod) {
        let rtc = &mut self.power.rtc_timer_update;
        rtc.modify_rtc_timer_update_control(|w| {
            w.set_lp_clock_sync_enable();
        });
        rtc.modify_slow_clock_calibration(|w| {
            w.set_value(period.0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::ieee80211::registers::HostWords;

    fn steps(hertz: u32) -> Option<u32> {
        let period = SlowClockPeriod::of(Hertz::new(hertz).expect("a rate"))?;
        Some(period.0.get())
    }

    /// The vendor's word of a clock that `counted` crystal cycles of 40 MHz measured over 1 024 of
    /// its own.
    ///
    /// SOURCE: ESP-IDF 4d59230d `components/esp_hw_support/port/esp32s31/rtc_time.c:176-190`
    /// (`rtc_clk_cal`), then the adapter's shift.
    fn vendor_s(counted: u64) -> u32 {
        let divider = 40 * 1024;
        let period = ((counted << 19) + divider / 2 - 1) / divider;
        u32::try_from(period >> 7).expect("a period of the word")
    }

    /// Two boards' counts, by the rate the bootstrap hands on: whole hertz, rounded down.
    #[test]
    fn a_measured_rate_gives_the_vendor_s_word() {
        for (counted, word) in [(272_376_u64, 27_237), (289_852, 28_985)] {
            let rate = u32::try_from(40_000_000 * 1024 / counted).expect("a rate");
            assert_eq!((vendor_s(counted), steps(rate)), (word, Some(word)));
        }
    }

    #[test]
    fn a_period_past_eighteen_bits_is_none() {
        assert_eq!(steps(15_626), Some(262_127));
        assert_eq!(steps(15_625), None);
        assert_eq!(steps(1), None);
        assert_eq!(steps(u32::MAX), Some(0));
    }

    #[test]
    fn the_period_is_published_and_its_word_s_other_bits_are_kept() {
        for fill in [0, u32::MAX] {
            let mut memory = HostWords::filled(fill);
            let mut owners = memory.owners();
            let period = SlowClockPeriod::of(Hertz::constant::<150_380>()).expect("a period");
            owners.registers.start_timer_update_by_slow_clock(period);
            let rtc = &owners.registers.power.rtc_timer_update;
            assert!(rtc.read_rtc_timer_update_control().lp_clock_sync_enable());
            let word = rtc.read_slow_clock_calibration();
            assert_eq!(word.value(), period.0);
            assert_eq!(word.bits_18_31_opaque().get(), fill >> 18);
        }
    }
}
