//! LP-fast's source: one store of the selector, then the switch's settle.
//!
//! SOURCE: ESP-IDF 4d59230d `rtc_clk.c:122-126` (`rtc_clk_fast_src_set`):
//! the selector is written, `SOC_DELAY_RTC_FAST_CLK_SWITCH` waited, and
//! nothing read back.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{Deadlines, Duration};
pub use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{LpFastClock, LpFastSource};
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline, BootWait, WaitFailure};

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
    budget: BootBudget,
    clock: &'k K,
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
    /// `budget` is far above the switch's settle.
    pub fn of(fast: LpFastClock<P>, budget: BootBudget, clock: &'k K) -> Self {
        let mut level = Self {
            fast,
            budget,
            clock,
        };
        level.to(LpFastSource::RcFast);
        level
    }

    fn to(&mut self, source: LpFastSource) {
        let profile = Profile {
            source,
            settle: SWITCH,
        };
        loop {
            let deadline = BootDeadline::start(self.clock, self.budget);
            if select(&mut self.fast, &profile, &deadline).is_ok() {
                return;
            }
        }
    }
}

impl<P: Placement, K: Clock + ?Sized> Drop for RcFast<'_, P, K> {
    fn drop(&mut self) {
        self.to(LpFastSource::Xtal);
    }
}
