//! The brownout detector's register port for the family driver, and the
//! analog bus as the driver's threshold port, with the boot's wait as the
//! bus's: where the HAL joins the family's driver to the bus.
//! The application policy: ESP-IDF's application replaces the
//! bootloader's analog mode-1 reset with the software-controlled mode-0
//! detector, once, before the application runs, and the boot stops unless
//! the detector reads back in that policy.
//!
//! SOURCE: ESP-IDF 4d59230d `esp_brownout_init`
//! (`components/esp_hw_support/power_supply/brownout.c`), run at startup by
//! `init_brownout` (`components/esp_system/startup_funcs.c`), in the
//! register order of `brownout_hal_config`
//! (`components/esp_hal_pmu/brownout_hal.c`,
//! `components/esp_hal_pmu/esp32s31/include/hal/brownout_ll.h`). The
//! ESP32-S31 has no `ESP_BROWNOUT_USE_INTR`, so it configures mode 0 with
//! the hardware reset enabled, flash and RF power-down, at
//! `ESP_BROWNOUT_DET_LVL` 7 (about 2.4 V), the S31 default of
//! `components/esp_hw_support/power_supply/port/esp32s31/Kconfig.power`;
//! esp-hal 1f646c5 `esp-hal/src/rtc_cntl/brownout.rs` (`configure`) follows
//! the same order. The interrupt enables (`LP_ANA.INT_ENA`) are left as
//! found: no handler is installed.

use crate::peripherals::analog_bus::{self, Fault, Master, Request, routed_field};
use crate::wait::Wait;
use oer_chips_esp32s31_pac::{analog_i2c, instances, lp_ana::LpAnaBrownout};
use oer_chips_family_boot::{
    Access,
    drivers::brownout::{Mode0, Registers, Settings, ThresholdBus},
    wait::{BoundedWait, WaitFailure},
};
use oer_chips_family_registers_analog_i2c::{AnalogField, FieldValue};
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;
use oer_portable_mmio::{Fixed, Placement};

#[cfg(test)]
mod tests;

/// The detector's threshold field on its routed byte.
pub const BROWNOUT_THRESHOLD: AnalogField<Request> =
    match routed_field(analog_i2c::ulp_bod::i2c_bod_threshold::I2C_BOD_THRESHOLD) {
        Some(field) => field,
        None => panic!("a host serves the brownout block"),
    };

/// A threshold level in its field, made by [`AnalogField::place`] on
/// [`BROWNOUT_THRESHOLD`].
pub type BrownoutLevel = FieldValue<Request>;

/// The boot's wait for the bus: a named boot wait under the boot's
/// deadline, each use one poll counted from its own start.
impl<C: Clock + ?Sized> Wait for BoundedWait<'_, '_, C> {
    type Exhausted = WaitFailure;
    fn until_idle(self, mut idle: impl FnMut() -> bool) -> Result<(), WaitFailure> {
        self.poll(|| idle().then_some(()))
    }
}

/// The boot's threshold port: the bus writes the brownout field to its end,
/// each of its waits a use of `wait`.
impl<P: Placement> ThresholdBus for Master<'_, P> {
    type Value = FieldValue<Request>;
    type Fault = Fault<WaitFailure>;
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: FieldValue<Request>,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), Fault<WaitFailure>> {
        analog_bus::write_field(self.renew(), value, wait)
    }
}

/// The analog bus lent to the threshold's driver with its master's clock
/// on: the clock switches off when the lend ends, after the bus's last
/// transaction.
pub struct ClockedBus<'a, P: Placement = Fixed<{ instances::i2c_ana_mst::BASE }>> {
    master: Master<'a, P>,
    _clock: super::AnalogMasterClockOn<
        'a,
        Fixed<{ instances::modem_lpcon::BASE }>,
        Fixed<{ instances::modem_syscon::BASE }>,
    >,
}

impl<'a, P: Placement> ClockedBus<'a, P> {
    /// Lend `master` while `clock` is on.
    pub(crate) fn new(
        master: Master<'a, P>,
        clock: super::AnalogMasterClockOn<
            'a,
            Fixed<{ instances::modem_lpcon::BASE }>,
            Fixed<{ instances::modem_syscon::BASE }>,
        >,
    ) -> Self {
        Self {
            master,
            _clock: clock,
        }
    }
}

/// The threshold port of a bus whose clock is on.
impl<P: Placement> ThresholdBus for ClockedBus<'_, P> {
    type Value = FieldValue<Request>;
    type Fault = Fault<WaitFailure>;
    fn write_field<C: Clock + ?Sized>(
        &mut self,
        value: FieldValue<Request>,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), Fault<WaitFailure>> {
        self.master.write_field(value, wait)
    }
}

/// The brownout detector's control words.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BrownoutRegisters<P: Placement = Fixed<{ instances::lp_ana_peri::BASE }>>(
    LpAnaBrownout<P>,
);

impl BrownoutRegisters {
    /// Own the bootstrap's brownout part.
    pub(crate) fn new(part: LpAnaBrownout) -> Self {
        Self(part)
    }
}

impl<P: Placement> Registers for BrownoutRegisters<P> {
    type Wait = U32<10>;
    fn configure_mode0(&mut self, _: Access<'_>, settings: Settings<Self::Wait>) {
        // brownout_ll_ana_reset_enable(false): take mode 1 into software
        // control, then disarm its reset.
        self.0.modify_fib_enable(|w| {
            w.clear_bod_mode1_fib();
        });
        self.0.modify_bod_mode1_cntl(|w| {
            w.clear_bod_mode1_reset_ena();
        });
        self.0.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_intr_wait(settings.interrupt_wait);
        });
        self.0.modify_bod_mode0_cntl(|w| {
            w.assign_bod_mode0_close_flash_ena(settings.close_flash);
        });
        self.0.modify_bod_mode0_cntl(|w| {
            w.assign_bod_mode0_pd_rf_ena(settings.power_down_rf);
        });
        // brownout_ll_clear_count
        self.0.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_cnt_clr();
        });
        self.0.modify_bod_mode0_cntl(|w| {
            w.clear_bod_mode0_cnt_clr();
        });
        // brownout_ll_reset_config(true, 0x3ff, BROWNOUT_RESET_LEVEL_SYSTEM)
        self.0.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_reset_wait(settings.reset_wait);
        });
        self.0.modify_bod_mode0_cntl(|w| {
            w.assign_bod_mode0_reset_ena(settings.reset_enabled);
        });
        self.0.modify_bod_mode0_cntl(|w| {
            w.assign_bod_mode0_reset_sel(settings.system_reset);
        });
    }

    fn enable(&mut self, _: Access<'_>) {
        self.0.modify_bod_mode0_cntl(|w| {
            w.set_bod_mode0_intr_ena();
        });
    }
    fn mode0(&self, _: Access<'_>) -> Mode0<Self::Wait> {
        let word = self.0.read_bod_mode0_cntl();
        Mode0 {
            enabled: word.bod_mode0_intr_ena(),
            settings: Settings {
                interrupt_wait: word.bod_mode0_intr_wait(),
                reset_wait: word.bod_mode0_reset_wait(),
                close_flash: word.bod_mode0_close_flash_ena(),
                power_down_rf: word.bod_mode0_pd_rf_ena(),
                reset_enabled: word.bod_mode0_reset_ena(),
                system_reset: word.bod_mode0_reset_sel(),
            },
        }
    }
    fn mode1_software(&self, _: Access<'_>) -> bool {
        !self.0.read_fib_enable().bod_mode1_fib()
    }
    fn mode1_reset(&self, _: Access<'_>) -> bool {
        self.0.read_bod_mode1_cntl().bod_mode1_reset_ena()
    }
}
#[cfg(any(test, feature = "test-support"))]
impl<'a> BrownoutRegisters<oer_portable_mmio::Host<'a>> {
    /// The detector's words over host memory from the instance's base.
    pub fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        LpAnaBrownout::host(words).map(Self)
    }
}
