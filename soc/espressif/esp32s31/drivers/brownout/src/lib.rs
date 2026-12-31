#![no_std]
#![forbid(unsafe_code)]

//! The brownout detector's application policy, set up once by the
//! bootstrap: ESP-IDF's application replaces the loader's analog mode-1
//! reset with the software-controlled mode-0 detector before the
//! application runs.
//!
//! [`apply`] is lent the detector and the analog bus's master (its clock
//! on) and writes, in the vendor's order:
//! 1. mode 0's configuration ([`BrownoutDetector::configure_mode0`]);
//! 2. the profile's threshold level over the bus, a field write whose
//!    four waits are each a copy of the profile's wait under the boot's
//!    deadline. The detector's field is routed in an inline const at the
//!    call; a [`Level`] fits it by its type, so its placement refuses
//!    nothing;
//! 3. the event's enable ([`BrownoutDetector::enable_event`]).
//!
//! Like the vendor's, it reads nothing back. A threshold that does not end
//! is the bus's fault, before the event is armed.
//!
//! The program that the bootstrap starts takes the detector running ([`taken`]), and may switch it
//! off ([`off`]) and on again ([`on`]). None of the three touches the threshold: the bootstrap
//! writes it once, and in a running program the analog bus it lies behind is the PHY's.
//!
//! SOURCE: ESP-IDF 4d59230d `esp_brownout_init`
//! (`components/esp_hw_support/power_supply/brownout.c`), run at startup
//! by `init_brownout` (`components/esp_system/startup_funcs.c`), in the
//! order of `brownout_hal_config` (`components/esp_hal_pmu/brownout_hal.c`).
//! The ESP32-S31 has no `ESP_BROWNOUT_USE_INTR`: mode 0 with the hardware
//! reset, flash and RF power-down. The interrupt enables (`LP_ANA.INT_ENA`)
//! are not written: no handler is installed.

#[cfg(test)]
extern crate std;

use oer_ip_espressif_i2c_ana_mst_block::{Fault, Master, write_field};
/// What mode 0's brownout does to the flash.
pub use oer_ip_espressif_lp_ana_block::registers::bod_mode0_cntl::BodMode0CloseFlashEna as FlashAction;
/// What mode 0's brownout does to the RF circuits.
pub use oer_ip_espressif_lp_ana_block::registers::bod_mode0_cntl::BodMode0PdRfEna as RfAction;
/// Whether mode 0's brownout resets.
pub use oer_ip_espressif_lp_ana_block::registers::bod_mode0_cntl::BodMode0ResetEna as ResetAction;
/// The level mode 0's reset takes.
pub use oer_ip_espressif_lp_ana_block::registers::bod_mode0_cntl::BodMode0ResetSel as ResetLevel;
pub use oer_ip_espressif_lp_ana_block::{
    BrownoutDetector, BrownoutOn, Cycles, Found, Mode0Settings,
};
use oer_portable_machine_mmio::Placement;
use oer_portable_time_contracts_clock::Clock;
pub use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::brownout::{Level, THRESHOLD};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::routed_field;
use oer_soc_espressif_family_boot::wait::{Boot, BootDeadline, BootWait, WaitFailure};

#[cfg(test)]
mod tests;

/// Mode 0 as the application has it, in both stages: a system reset in hardware, with the flash
/// suspended and the RF circuits off.
///
/// SOURCE: ESP-IDF 4d59230d `brownout.c` (`esp_brownout_init`, without
/// `CONFIG_ESP_BROWNOUT_USE_INTR`), `brownout_hal.c`, `esp32s31/brownout_ll.h`: waits 2 and
/// 0x3ff.
pub const SETTINGS: Mode0Settings = Mode0Settings {
    interrupt_wait: Cycles::constant::<2>(),
    reset_wait: Cycles::constant::<0x3ff>(),
    flash: FlashAction::FlashSuspended,
    rf: RfAction::RfPoweredDown,
    reset: ResetAction::Reset,
    reset_level: ResetLevel::System,
};

/// Mode 0 of a detector that is off: it does nothing to the chip.
///
/// SOURCE: ESP-IDF 4d59230d `brownout.c`, `esp_brownout_disable`: `brownout_hal_config` of a
/// configuration whose every member is zero.
pub const OFF: Mode0Settings = Mode0Settings {
    flash: FlashAction::FlashLeftOn,
    rf: RfAction::RfLeftOn,
    reset: ResetAction::NoReset,
    ..SETTINGS
};

/// Take the detector over as the bootstrap left it: with the control words of [`SETTINGS`] it
/// writes nothing. Otherwise it writes them all, the event's enable last.
///
/// The threshold is not compared. The bootstrap wrote it once, over the analog bus, which is the
/// PHY's from here on, and nothing else in either stage writes it.
pub fn taken<P: Placement>(running: &mut BrownoutOn<P>) -> Found {
    let found = running.detector().found(SETTINGS);
    if found == Found::Differs {
        running.set_up_anew(SETTINGS);
    }
    found
}

/// Switch the detector off: from here on a supply that sinks resets nothing.
///
/// In the order of the vendor's `esp_brownout_disable`, which its deep sleep alone calls, without
/// its write of level 0 to the threshold: that lies behind the PHY's bus, and a detector whose
/// event and reset are off acts by no level.
///
/// SOURCE: ESP-IDF 4d59230d `brownout.c`, `brownout_hal.c`.
pub fn off<P: Placement>(running: BrownoutOn<P>) -> BrownoutDetector<P> {
    running.switched_off(OFF)
}

/// Switch the detector on again, by the threshold that the bootstrap wrote.
pub fn on<P: Placement>(mut detector: BrownoutDetector<P>) -> BrownoutOn<P> {
    detector.configure_mode0(SETTINGS);
    detector.enable_event();
    BrownoutOn::handed_over(detector)
}

/// The bootstrap's policy: mode 0's configuration, the threshold's level and its
/// write's wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub settings: Mode0Settings,
    pub level: Level,
    pub threshold_wait: BootWait,
}

/// Configure mode 0, write the profile's threshold level to its end, then
/// arm the event.
///
/// # Errors
///
/// A wait of the threshold's write passed its bound or the boot's
/// deadline: the bus's fault, with the byte it stopped at. The event is
/// not armed.
pub fn apply<P: Placement, Q: Placement, C: Clock<Boot> + ?Sized>(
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
                Some(field) => field,
                None => panic!("a host serves the brownout block"),
            }
        }
        .place(profile.level.code()),
        deadline.bounded(profile.threshold_wait),
    )?;
    detector.enable_event();
    Ok(())
}
