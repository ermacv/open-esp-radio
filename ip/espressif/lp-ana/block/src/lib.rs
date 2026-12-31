#![no_std]
#![forbid(unsafe_code)]

//! The brownout detector of the LP analog peripheral: one device over the unit's division [`registers::Brownout`],
//! [`BrownoutDetector`] while it is off or being set up, and [`BrownoutOn`]
//! while it watches the supply. Its atoms write: mode 0's
//! configuration, a fixed series in the vendor's order, and its event's
//! enable. The detector's threshold lies in the analog register space, in
//! a block that is the chip's.
//!
//! SOURCE: ESP-IDF 4d59230d `brownout_hal_config`
//! (`components/esp_hal_pmu/brownout_hal.c`) and the ESP32-S31's
//! `components/esp_hal_pmu/esp32s31/include/hal/brownout_ll.h`.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

/// The registers and the divisions, rendered from the unit's facts.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "generated, for good: the value form of a one-bit field (`assign_`) takes the bit's value, one fact and not a choice of behaviour; a literal has the pair without an argument"
)]
pub mod registers {
    include!(concat!(env!("OUT_DIR"), "/registers.rs"));
}

use registers::{
    Brownout,
    bod_mode0_cntl::{BodMode0CloseFlashEna, BodMode0PdRfEna, BodMode0ResetEna, BodMode0ResetSel},
};

#[cfg(test)]
mod tests;

/// A wait of the detector from the brownout signal on, in cycles of the clock that it counts: no time, for the vendor
/// names that clock on the ESP32-C5 alone (LP_FAST_CLK, ESP_IDF_4D59230D_C5_LP_ANALOG_PERI).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cycles(U32<10>);

impl Cycles {
    /// `COUNT` cycles; more than the detector counts does not compile.
    ///
    /// ```compile_fail,E0080
    /// use oer_ip_espressif_lp_ana_block::Cycles;
    /// const TOO_LONG: Cycles = Cycles::constant::<1024>();
    /// ```
    pub const fn constant<const COUNT: u32>() -> Self {
        Self(U32::constant::<COUNT>())
    }
}

/// Mode 0's configuration: its two waits, what its
/// brownout does to the flash and the RF circuits, and its reset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode0Settings {
    /// The wait from the detection to the event (`BOD_MODE0_INTR_WAIT`).
    pub interrupt_wait: Cycles,
    /// The wait from the detection to the reset (`BOD_MODE0_RESET_WAIT`).
    pub reset_wait: Cycles,
    /// The flash (`BOD_MODE0_CLOSE_FLASH_ENA`).
    pub flash: BodMode0CloseFlashEna,
    /// The RF circuits (`BOD_MODE0_PD_RF_ENA`).
    pub rf: BodMode0PdRfEna,
    /// The reset (`BOD_MODE0_RESET_ENA`).
    pub reset: BodMode0ResetEna,
    /// The level of that reset (`BOD_MODE0_RESET_SEL`).
    pub reset_level: BodMode0ResetSel,
}

/// What an owner found in the detector's control words, against those that it wants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Found {
    AsWanted,
    Differs,
}

/// The brownout detector's control words, off or being set up.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BrownoutDetector<P: Placement> {
    part: Brownout<P>,
}

impl<P: Placement> BrownoutDetector<P> {
    /// The device over its partition.
    pub fn new(part: Brownout<P>) -> Self {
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
            w.set_bod_mode0_intr_wait(settings.interrupt_wait.0);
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
            w.set_bod_mode0_reset_wait(settings.reset_wait.0);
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
            interrupt_wait: Cycles(mode0.bod_mode0_intr_wait()),
            reset_wait: Cycles(mode0.bod_mode0_reset_wait()),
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
pub struct BrownoutOn<P: Placement> {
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
