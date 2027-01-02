//! LP-fast's source: one store of the selector, then the switch's settle.
//!
//! SOURCE: ESP-IDF 4d59230d `rtc_clk.c:122-126` (`rtc_clk_fast_src_set`):
//! the selector is written, `SOC_DELAY_RTC_FAST_CLK_SWITCH` waited, and
//! nothing read back.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{Deadlines, Duration};
pub use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{LpFastClock, LpFastSource};
use oer_soc_espressif_family_boot::wait::{BootDeadline, BootWait, Tries, WaitFailure};

#[cfg(test)]
mod tests;

/// The source LP-fast runs from and the switch's settle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub source: LpFastSource,
    pub settle: BootWait,
}

/// Select the profile's source, then hold the switch's settle. The source
/// is selected even where the boot's deadline does not admit the settle.
///
/// # Errors
///
/// The deadline did not admit the settle.
pub fn select<P: Placement, C: Clock<D> + ?Sized, D: Deadlines>(
    clock: &mut LpFastClock<P>,
    profile: &Profile,
    deadline: &BootDeadline<'_, C, D>,
) -> Result<(), WaitFailure> {
    clock.select(profile.source);
    deadline.hold(profile.settle)
}

/// The LP system's fast clock on the fast RC oscillator; its end puts it on the crystal, where the start has it.
///
/// The power unit and the RTC watchdog work by this clock: on a crystal that the sleep switches off, nothing ends the
/// sleep.
///
/// SOURCE: HW_S31_DEEP_SLEEP_WAKES_20270102; ESP-IDF b30ad8ba
/// `components/esp_hw_support/port/esp32s31/Kconfig.rtc:36-55` (as this clock the crystal keeps powered in a sleep).
#[must_use = "the clock is on the oscillator for as long as its guard lives"]
pub struct RcFast<'k, P: Placement, K: Clock + ?Sized> {
    fast: LpFastClock<P>,
    tries: Tries,
    clock: &'k K,
    stands: Stands,
}

/// The clock did not get to the oscillator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotOn {
    pub why: WaitFailure,
    /// The way back, as [`RcFast::end`] answers it.
    pub back: Result<(), WaitFailure>,
}

/// Whether a level's end is still to be made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stands {
    Up,
    /// Its end was made, and answered.
    Ended,
}

/// Longer than the 3 us that the vendor gives the switch.
///
/// SOURCE: ESP-IDF b30ad8ba `components/esp_hw_support/port/esp32s31/rtc_clk.c:137-141` (`SOC_DELAY_RTC_FAST_CLK_SWITCH`).
const SWITCH: BootWait = const {
    match BootWait::new("lp-fast-switch", Duration::from_micros(5)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

impl<'k, P: Placement, K: Clock + ?Sized> RcFast<'k, P, K> {
    /// # Errors
    /// The switch's settle was not held in any of `tries`: the crystal is selected again.
    pub fn of(fast: LpFastClock<P>, tries: Tries, clock: &'k K) -> Result<Self, NotOn> {
        let mut level = Self {
            fast,
            tries,
            clock,
            stands: Stands::Up,
        };
        match level.to(LpFastSource::RcFast) {
            Ok(()) => Ok(level),
            Err(why) => Err(NotOn {
                why,
                back: level.end(),
            }),
        }
    }

    /// The clock on the crystal again.
    ///
    /// # Errors
    /// The switch's settle was not held in any of the tries: the crystal is selected.
    pub fn end(mut self) -> Result<(), WaitFailure> {
        self.stands = Stands::Ended;
        self.to(LpFastSource::Xtal)
    }

    fn to(&mut self, source: LpFastSource) -> Result<(), WaitFailure> {
        let profile = Profile {
            source,
            settle: SWITCH,
        };
        let fast = &mut self.fast;
        self.tries
            .until(self.clock, |deadline| select(fast, &profile, deadline))
    }
}

impl<P: Placement, K: Clock + ?Sized> Drop for RcFast<'_, P, K> {
    /// The last resort, for a scope left without [`RcFast::end`]: the same, and nobody hears of it.
    fn drop(&mut self) {
        if self.stands == Stands::Up && self.to(LpFastSource::Xtal).is_ok() {
            self.stands = Stands::Ended;
        }
    }
}
