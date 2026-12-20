#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The brownout detector's application policy, set up once by the
//! bootstrap: ESP-IDF's application replaces the loader's analog mode-1
//! reset with the software-controlled mode-0 detector before the
//! application runs.
//!
//! [`apply`] is lent the detector and the analog bus's master (its clock
//! on) and writes, in the vendor's order:
//! 1. mode 0's configuration ([`BrownoutDetector::configure_mode0`]);
//! 2. the threshold's level `LEVEL` over the bus, a field write whose four
//!    waits are each a copy of the profile's wait under the boot's
//!    deadline. The detector's field is routed and the level placed on it
//!    in an inline const at the call, so a level that does not fit fails
//!    the build;
//! 3. the event's enable ([`BrownoutDetector::enable_event`]).
//!
//! Like the vendor's, it reads nothing back. A threshold that does not end
//! is the bus's fault, before the event is armed.
//!
//! SOURCE: ESP-IDF 4d59230d `esp_brownout_init`
//! (`components/esp_hw_support/power_supply/brownout.c`), run at startup
//! by `init_brownout` (`components/esp_system/startup_funcs.c`), in the
//! order of `brownout_hal_config` (`components/esp_hal_pmu/brownout_hal.c`).
//! The ESP32-S31 has no `ESP_BROWNOUT_USE_INTR`: mode 0 with the hardware
//! reset, flash and RF power-down. The interrupt enables (`LP_ANA.INT_ENA`)
//! are left as found: no handler is installed.

#[cfg(test)]
extern crate std;

use oer_chips_esp32s31_ip_i2c_ana_mst::{Fault, Master, routed_field, write_field};
pub use oer_chips_esp32s31_ip_lp_ana::{
    BrownoutDetector, FlashAction, Mode0Settings, ResetAction, ResetLevel, RfAction, THRESHOLD,
};
use oer_chips_family_boot::wait::{BootDeadline, BootWait, WaitFailure};
use oer_portable_clock::Clock;
use oer_portable_mmio::Placement;

#[cfg(test)]
mod tests;

/// The policy: mode 0's configuration and the threshold's wait. The
/// threshold's level is [`apply`]'s `LEVEL`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub settings: Mode0Settings,
    pub threshold_wait: BootWait,
}

/// Configure mode 0, write the threshold's `LEVEL` (the code of the
/// detector's 3-bit field) to its end, then arm the event.
///
/// # Errors
///
/// A wait of the threshold's write passed its bound or the boot's
/// deadline: the bus's fault, with the byte it stopped at. The event is
/// not armed.
pub fn apply<const LEVEL: u8, P: Placement, Q: Placement, C: Clock + ?Sized>(
    detector: &mut BrownoutDetector<P>,
    master: Master<'_, Q>,
    profile: &Profile,
    deadline: &BootDeadline<'_, C>,
) -> Result<(), Fault<WaitFailure>> {
    detector.configure_mode0(profile.settings);
    write_field(
        master,
        const {
            match routed_field(THRESHOLD) {
                Some(field) => match field.place(LEVEL) {
                    Some(level) => level,
                    None => panic!("the level fits the threshold field"),
                },
                None => panic!("a host serves the brownout block"),
            }
        },
        deadline.bounded(profile.threshold_wait),
    )?;
    detector.enable_event();
    Ok(())
}
