#![no_std]
#![forbid(unsafe_code)]

//! The brownout detector of `LP_ANA`: one device over the PAC's `LpAnaBrownout`
//! partition, [`BrownoutDetector`] while it is off or being set up, and [`BrownoutOn`]
//! while it watches the supply. Its atoms write: mode 0's
//! configuration, a fixed series in the vendor's order, and its event's
//! enable. The detector's threshold lies in the analog register space:
//! the block names its field, [`THRESHOLD`], as the PAC gives it,
//! unrouted; the detector's driver routes it with the analog bus's
//! `routed_field` and writes a level placed on it over the bus.
//!
//! SOURCE: ESP-IDF 4d59230d `brownout_hal_config`
//! (`components/esp_hal_pmu/brownout_hal.c`) and the S31's
//! `components/esp_hal_pmu/esp32s31/include/hal/brownout_ll.h`.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
/// The detector's threshold field (`I2C_BOD_THRESHOLD`, ULP_BOD's byte 5,
/// bits 2..0), unrouted; its values are the [`Level`]s.
pub use oer_soc_espressif_esp32s31_pac::analog_i2c::ulp_bod::i2c_bod_threshold::I2C_BOD_THRESHOLD as THRESHOLD;
/// The supply voltage below which the detector trips: the threshold's
/// named levels.
pub use oer_soc_espressif_esp32s31_pac::analog_i2c::ulp_bod::i2c_bod_threshold::I2cBodThreshold as Level;
/// What mode 0's brownout does to the flash.
pub use oer_soc_espressif_esp32s31_pac::lp_ana::bod_mode0_cntl::BodMode0CloseFlashEna as FlashAction;
/// What mode 0's brownout does to the RF circuits.
pub use oer_soc_espressif_esp32s31_pac::lp_ana::bod_mode0_cntl::BodMode0PdRfEna as RfAction;
/// Whether mode 0's brownout resets.
pub use oer_soc_espressif_esp32s31_pac::lp_ana::bod_mode0_cntl::BodMode0ResetEna as ResetAction;
/// The level mode 0's reset takes.
pub use oer_soc_espressif_esp32s31_pac::lp_ana::bod_mode0_cntl::BodMode0ResetSel as ResetLevel;
use oer_soc_espressif_esp32s31_pac::{instances, lp_ana::LpAnaBrownout};

/// The fields of the LP system's bias reference (the ULP bandgap), which lie in the analog
/// register space beside the detector's threshold, unrouted: the driver of the reference
/// routes them as the detector's does.
///
/// SOURCE: ESP_IDF_B30AD8BA_S31_OCODE; HW_S31_BIAS_REFERENCE_20261225 ([`CODE`](bias::CODE)).
pub mod bias {
    use oer_soc_espressif_esp32s31_pac::analog_i2c::ulp_bod;

    /// The code that the reference's own calibration came to.
    pub use ulp_bod::bias_reference_code::CODE;
    /// The external code.
    pub use ulp_bod::bias_reference_external_code::EXT_CODE;
    /// The bandgap's part of the calibration ended.
    pub use ulp_bod::bias_reference_flags::BG_O_DONE_FLAG;
    /// The calibration ended.
    pub use ulp_bod::bias_reference_flags::O_DONE_FLAG;
    /// The calibration's reset, active low.
    pub use ulp_bod::bias_reference_reset::IR_RESETB;
    /// The external code drives the reference.
    pub use ulp_bod::i2c_bod_threshold::IR_FORCE_CODE;
}

#[cfg(test)]
mod tests;

/// Mode 0's configuration: its two waits in detector cycles, what its
/// brownout does to the flash and the RF circuits, and its reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode0Settings {
    /// The cycles from the detection to the event (`BOD_MODE0_INTR_WAIT`).
    pub interrupt_wait: U32<10>,
    /// The cycles from the detection to the reset (`BOD_MODE0_RESET_WAIT`).
    pub reset_wait: U32<10>,
    /// The flash (`BOD_MODE0_CLOSE_FLASH_ENA`).
    pub flash: FlashAction,
    /// The RF circuits (`BOD_MODE0_PD_RF_ENA`).
    pub rf: RfAction,
    /// The reset (`BOD_MODE0_RESET_ENA`).
    pub reset: ResetAction,
    /// The level of that reset (`BOD_MODE0_RESET_SEL`).
    pub reset_level: ResetLevel,
}

/// What an owner found in the detector's control words, against those that it wants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Found {
    AsWanted,
    Differs,
}

/// The brownout detector's control words, off or being set up.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BrownoutDetector<P: Placement = At<instances::LpAnaPeri>> {
    part: LpAnaBrownout<P>,
}

impl<P: Placement> BrownoutDetector<P> {
    /// The device over its partition.
    pub fn new(part: LpAnaBrownout<P>) -> Self {
        Self { part }
    }

    /// Take mode 1 into software control and disarm its reset, then write
    /// mode 0's configuration: the event's wait and actions, the count
    /// cleared, the reset's wait, enable and level. One write a field, in
    /// `brownout_hal_config`'s order.
    ///
    /// SOURCE: ESP-IDF 4d59230d `brownout_hal_config` (`brownout_hal.c`):
    /// `brownout_ll_ana_reset_enable(false)`,
    /// `brownout_ll_set_intr_wait_cycles`, `brownout_ll_enable_flash_suspend`,
    /// `brownout_ll_enable_rf_power_down`, `brownout_ll_clear_count`,
    /// `brownout_ll_reset_config` (`esp32s31/include/hal/brownout_ll.h`).
    pub fn configure_mode0(&mut self, settings: Mode0Settings) {
        // brownout_ll_ana_reset_enable(false): take mode 1 into software
        // control, then disarm its reset.
        self.part.modify_fib_enable(|w| {
            w.clear_bod_mode1_fib();
        });
        self.part.modify_bod_mode1_cntl(|w| {
            w.clear_bod_mode1_reset_ena();
        });
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_intr_wait(settings.interrupt_wait);
        });
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_close_flash_ena(settings.flash);
        });
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_pd_rf_ena(settings.rf);
        });
        // brownout_ll_clear_count
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_cnt_clr();
        });
        self.part.modify_bod_mode0_cntl(|w| {
            w.clear_bod_mode0_cnt_clr();
        });
        // brownout_ll_reset_config(reset, wait, level)
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_reset_wait(settings.reset_wait);
        });
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_reset_ena(settings.reset);
        });
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_reset_sel(settings.reset_level);
        });
    }

    /// Arm mode 0's event (`brownout_ll_bod_enable(true)`).
    pub fn enable_event(&mut self) {
        self.part.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_intr_ena();
        });
    }

    /// Disarm mode 0's event (`brownout_ll_bod_enable(false)`).
    pub fn disable_event(&mut self) {
        self.part.modify_bod_mode0_cntl(|w| {
            w.clear_bod_mode0_intr_ena();
        });
    }

    /// Mode 0's configuration, as the words hold it.
    pub fn mode0(&self) -> Mode0Settings {
        let mode0 = self.part.read_bod_mode0_cntl();
        Mode0Settings {
            interrupt_wait: mode0.bod_mode0_intr_wait(),
            reset_wait: mode0.bod_mode0_reset_wait(),
            flash: mode0.bod_mode0_close_flash_ena(),
            rf: mode0.bod_mode0_pd_rf_ena(),
            reset: mode0.bod_mode0_reset_ena(),
            reset_level: mode0.bod_mode0_reset_sel(),
        }
    }

    /// Whether mode 0's event is armed.
    pub fn armed(&self) -> bool {
        self.part.read_bod_mode0_cntl().bod_mode0_intr_ena()
    }

    /// Whether the control words are what [`Self::configure_mode0`] of `settings` and
    /// [`Self::enable_event`] leave. The threshold is not among them: it lies behind the analog
    /// bus.
    pub fn found(&self, settings: Mode0Settings) -> Found {
        if self.mode0() == settings
            && self.armed()
            && !self.part.read_bod_mode0_cntl().bod_mode0_cnt_clr()
            && !self.part.read_fib_enable().bod_mode1_fib()
            && !self.part.read_bod_mode1_cntl().bod_mode1_reset_ena()
        {
            Found::AsWanted
        } else {
            Found::Differs
        }
    }
}

/// The detector while it watches the supply. It is no guard: a program that lets it go leaves the
/// supply watched.
#[must_use = "dropping it leaves the detector on, and no owner to switch it off"]
pub struct BrownoutOn<P: Placement = At<instances::LpAnaPeri>> {
    detector: BrownoutDetector<P>,
}

impl<P: Placement> BrownoutOn<P> {
    /// The detector as an earlier stage hands it over, running.
    pub const fn handed_over(detector: BrownoutDetector<P>) -> Self {
        Self { detector }
    }

    /// The device's words, to be read: what is on is switched off by [`Self::switched_off`] alone.
    pub const fn detector(&self) -> &BrownoutDetector<P> {
        &self.detector
    }

    /// Write every control word anew: mode 0 as `settings` say, then its event armed.
    pub fn set_up_anew(&mut self, settings: Mode0Settings) {
        self.detector.configure_mode0(settings);
        self.detector.enable_event();
    }

    /// Switch it off: mode 0 as `settings` say, then its event disarmed. The device that is off is
    /// had by nothing else.
    pub fn switched_off(self, settings: Mode0Settings) -> BrownoutDetector<P> {
        let Self { mut detector } = self;
        detector.configure_mode0(settings);
        detector.disable_event();
        detector
    }
}
