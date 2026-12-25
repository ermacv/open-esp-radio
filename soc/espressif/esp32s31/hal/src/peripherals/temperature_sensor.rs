//! The temperature sensor: a device beside the analog bus, above the PHY.
//!
//! Its words are its unit's (`ip/espressif/tsens`), its clock and reset
//! (`LP_PERICLKRST.TSENS_CTRL`) and the peripheral (SAR) analog I2C's power
//! and reset (`PMU.ANA_PERI_PWR_CTRL`), whose SAR block holds the sensor's
//! range. The split hands the device to the composition, which powers it
//! and lends the powered sensor to what reads it.
//!
//! Two types: [`TemperatureDevice`], the device off, and
//! [`PoweredTemperature`], made from it by a power-on and switching it off
//! at its end. The reading ([`PoweredTemperature::read`], rev0 ROM
//! `phy_tsens_temp_read`) is the powered sensor's, over the analog bus's
//! master lent for its transactions.
//!
//! SOURCE: pinned IDF `phy_override.c::phy_set_tsens_power`,
//! `sar_tsens_ctrl.c`, `sar_periph_ctrl_common.c` and S31
//! `regi2c_ctrl_ll.h` (the power and reset edges), complete
//! `phy_tsens_read_init` (the readout path), rev0 ROM `phy_tsens_temp_read`
//! (the reading).
#![forbid(unsafe_code)]

use oer_soc_espressif_esp32s31_pac::{
    analog_i2c, dictionaries::Reset, lp_peri_clkrst::tsens_ctrl::LpTsensClkEn,
};

use crate::radio::phy::registers::{ChipPlacement, RadioPlacement};
use oer_ip_espressif_tsens_block::{PowerUp, Sensor};
use oer_portable_bus_byte_registers::{ByteField, FieldValue};
use oer_portable_time_contracts_settle::Wait;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::{self as analog_bus, Master, Request};

pub use oer_ip_espressif_tsens_block::Range;

pub mod ops;

/// Named minimum settle between asserting SAR-I2C reset and enabling power.
pub const SAR_I2C_RESET_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<1>();

/// The temperature sensor's device, off: its three words.
pub struct TemperatureDevice<P: RadioPlacement = ChipPlacement> {
    clock_reset: oer_soc_espressif_esp32s31_pac::lp_peri_clkrst::LpPericlkrst<P::LpPeri>,
    sensor: Sensor<P::Tsens>,
    sar: oer_soc_espressif_esp32s31_pac::pmu::PmuSarI2c<P::Pmu>,
}

impl TemperatureDevice {
    /// The device of the generated ownership partition. No MMIO.
    pub(crate) fn new(
        parts: oer_soc_espressif_esp32s31_pac::ownership::TemperatureSensorPeripherals,
    ) -> Self {
        Self {
            clock_reset: parts.lp_periclkrst,
            sensor: Sensor::new(parts.temperature_control),
            sar: parts.pmu_sar_i2c,
        }
    }
}

impl<P: RadioPlacement> TemperatureDevice<P> {
    /// The device over a journal's or a test's blocks.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn of_parts(
        clock_reset: oer_soc_espressif_esp32s31_pac::lp_peri_clkrst::LpPericlkrst<P::LpPeri>,
        sensor: Sensor<P::Tsens>,
        sar: oer_soc_espressif_esp32s31_pac::pmu::PmuSarI2c<P::Pmu>,
    ) -> Self {
        Self {
            clock_reset,
            sensor,
            sar,
        }
    }

    /// Power the sensor on for a registration: the readout path first
    /// (complete `phy_tsens_read_init`'s four read-modify-writes: the
    /// register bank, the clock, the readout and the conversion), then the
    /// power-on of [`Self::power_on`]. `settle` completes the named 1 µs
    /// settle between the SAR's reset and its power.
    pub fn power_on_for_registration(
        &mut self,
        settle: impl FnOnce(),
    ) -> PoweredTemperature<'_, P> {
        // REDUNDANT: the register bank's enable, and with it the readout's and
        // the conversion's below: three bits of LP_TSENS.CLK_CONF, which the
        // power-on's reset of the sensor clears. The word read 0 after six of
        // six registrations of ours and two of two of the vendor's, whose order
        // is this one, and the sensor was read in each
        // (HW_S31_TSENS_CLK_CONF_LOST_20261218). Not known: whether the reset
        // needs one of them set before it; they stay until a stand run.
        self.sensor.enable_register_bank();
        ops::set_clock(&mut self.clock_reset, LpTsensClkEn::Enabled);
        self.sensor.enable_readout();
        self.sensor.enable_conversion();
        self.power_on(settle)
    }

    /// Power the sensor on, the override's first acquire: the SAR's reset
    /// held, the settle, its power, its reset released; then the sensor's
    /// clock, its reset pulsed, its power.
    pub fn power_on(&mut self, settle: impl FnOnce()) -> PoweredTemperature<'_, P> {
        let core = SensorCore { device: self };
        core.device.write_power_on(settle);
        PoweredTemperature(core)
    }

    /// The power-on's writes.
    fn write_power_on(&mut self, settle: impl FnOnce()) {
        ops::hold_sar_reset(&mut self.sar);
        settle();
        ops::power_on_sar(&mut self.sar);
        ops::release_sar_reset(&mut self.sar);
        ops::set_clock(&mut self.clock_reset, LpTsensClkEn::Enabled);
        ops::set_reset(&mut self.clock_reset, Reset::Asserted);
        ops::set_reset(&mut self.clock_reset, Reset::Released);
        self.sensor.power(PowerUp::Enabled);
    }

    /// The switch-off's writes: the sensor's power, its clock, the SAR's
    /// power, the SAR's reset held. The override's last release writes the
    /// first three; the reset held leaves the word as the power-on's first
    /// write begins from. Known values whatever the sensor's state: a
    /// second switch-off writes what the first did.
    fn write_switch_off(&mut self) {
        self.sensor.power(PowerUp::Disabled);
        ops::set_clock(&mut self.clock_reset, LpTsensClkEn::Disabled);
        ops::power_off_sar(&mut self.sar);
        ops::hold_sar_reset(&mut self.sar);
    }

    /// The SAR's power and reset word as the record keeps it: a
    /// diagnostic's reading. Writes nothing.
    pub fn observe_power_word(&self) -> u32 {
        self.sar.read_ana_peri_pwr_ctrl().record_word()
    }
}

/// The core of the sensor's two guards: the device a power-on borrowed,
/// whose destructor is the switch-off.
struct SensorCore<'s, P: RadioPlacement> {
    device: &'s mut TemperatureDevice<P>,
}

impl<P: RadioPlacement> Drop for SensorCore<'_, P> {
    fn drop(&mut self) {
        self.device.write_switch_off();
    }
}

/// The temperature sensor powered: made from the device by a power-on, and
/// from a switched-off sensor by its power-on again. Letting it go switches
/// it off.
#[must_use = "letting the powered sensor go switches it off"]
pub struct PoweredTemperature<'s, P: RadioPlacement = ChipPlacement>(SensorCore<'s, P>);

/// The temperature sensor switched off while its owner keeps it for a
/// later power-on (RF closed between a close and a wake): made by
/// [`PoweredTemperature::switch_off`]. Letting it go writes the switch-off's
/// known values again.
#[must_use = "letting the sensor go writes its switch-off again"]
pub struct SwitchedOffTemperature<'s, P: RadioPlacement = ChipPlacement>(SensorCore<'s, P>);

impl<'s, P: RadioPlacement> SwitchedOffTemperature<'s, P> {
    /// The SAR's power and reset word while switched off: a diagnostic's
    /// reading. Writes nothing.
    pub fn observe_power_word(&self) -> u32 {
        self.0.device.observe_power_word()
    }

    /// Power the sensor on again: [`TemperatureDevice::power_on`]'s writes.
    pub fn power_on(self, settle: impl FnOnce()) -> PoweredTemperature<'s, P> {
        let SwitchedOffTemperature(core) = self;
        core.device.write_power_on(settle);
        PoweredTemperature(core)
    }
}

impl<'s, P: RadioPlacement> PoweredTemperature<'s, P> {
    /// Switch the sensor off and keep it for a later power-on: the
    /// switch-off's writes.
    pub fn switch_off(self) -> SwitchedOffTemperature<'s, P> {
        let PoweredTemperature(core) = self;
        core.device.write_switch_off();
        SwitchedOffTemperature(core)
    }

    /// The SAR's power and reset word while powered: a diagnostic's
    /// reading. Writes nothing.
    pub fn observe_power_word(&self) -> u32 {
        self.0.device.observe_power_word()
    }

    /// The powered sensor's reader, for one operation's readings.
    pub fn reader(&self) -> TemperatureReader<'_, P> {
        TemperatureReader {
            sensor: &self.0.device.sensor,
        }
    }
}

/// The reading of a powered sensor, lent to an operation: made from a
/// [`PoweredTemperature`] (and, for a journal's comparison of a procedure
/// that reads the sensor, from the device taken as powered).
pub struct TemperatureReader<'a, P: RadioPlacement = ChipPlacement> {
    sensor: &'a Sensor<P::Tsens>,
}

impl<P: RadioPlacement> Clone for TemperatureReader<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P: RadioPlacement> Copy for TemperatureReader<'_, P> {}

impl<P: RadioPlacement> TemperatureDevice<P> {
    /// The device's reader, the device taken as powered without a write: a
    /// journal's comparison of a procedure that reads the sensor, whose
    /// power is not its own.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reader_taken_as_powered(&self) -> TemperatureReader<'_, P> {
        TemperatureReader {
            sensor: &self.sensor,
        }
    }
}

impl<P: RadioPlacement> TemperatureReader<'_, P> {
    /// The sensor's code, its control word's output: one read.
    pub fn code(self) -> u8 {
        self.sensor.code()
    }

    /// The sensor's DAC field read over the bus: one transaction, its wait
    /// `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    pub fn read_dac<W: Wait>(
        self,
        master: Master<'_, P::I2c>,
        wait: W,
    ) -> Result<u8, analog_bus::Fault<W::Exhausted>> {
        analog_bus::read_field(master, DAC, wait)
    }

    /// `range` written over the bus, its field alone, so that the two bits above it stay as
    /// the power-on left them (HW_S31_TSENS_BITS_ABOVE_THE_RANGE_20261225): one transaction,
    /// its wait `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    pub fn write_range<W: Wait>(
        self,
        master: Master<'_, P::I2c>,
        range: Range,
        wait: W,
    ) -> Result<(), analog_bus::Fault<W::Exhausted>> {
        analog_bus::write_field(master, placed(range), wait)
    }
}

/// The sensor's DAC field on its routed byte.
const DAC: ByteField<Request> = match analog_bus::routed_field(
    analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC,
) {
    Some(field) => field,
    None => panic!("a host serves the field's block"),
};

/// `range`'s number in its field.
const fn placed(range: Range) -> FieldValue<Request> {
    const fn fits(range: Range) -> FieldValue<Request> {
        match DAC.place(range.dac()) {
            Some(placed) => placed,
            None => panic!("a range's number fits its field"),
        }
    }
    const TO_125: FieldValue<Request> = fits(Range::To125);
    const TO_100: FieldValue<Request> = fits(Range::To100);
    const TO_80: FieldValue<Request> = fits(Range::To80);
    const TO_50: FieldValue<Request> = fits(Range::To50);
    const TO_20: FieldValue<Request> = fits(Range::To20);
    match range {
        Range::To125 => TO_125,
        Range::To100 => TO_100,
        Range::To80 => TO_80,
        Range::To50 => TO_50,
        Range::To20 => TO_20,
    }
}

#[cfg(test)]
mod tests;
