//! LP-fast's source: one store of the selector, then the switch's settle.
//!
//! SOURCE: ESP-IDF 4d59230d `rtc_clk.c:122-126` (`rtc_clk_fast_src_set`):
//! the selector is written, `SOC_DELAY_RTC_FAST_CLK_SWITCH` waited, and
//! nothing read back.

use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::Deadlines;
pub use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{LpFastClock, LpFastSource};
use oer_soc_espressif_family_boot::wait::{BootDeadline, BootWait, WaitFailure};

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
