//! The temperature sensor: a device beside the analog bus, above the PHY.
//!
//! Its words are its block (`LP_TSENS`), its clock and reset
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

use oer_chips_esp32s31_pac::{
    analog_i2c, dictionaries::Reset, lp_peri_clkrst::tsens_ctrl::LpTsensClkEn, tsens::ctrl::PowerUp,
};

use crate::peripherals::analog_bus::{self, Master, Request};
use crate::radio::phy::registers::{ChipPlacement, RadioPlacement};
use crate::wait::Wait;
use oer_chips_family_registers_analog_i2c::{AnalogField, FieldValue};

pub mod ops;

/// Named minimum settle between asserting SAR-I2C reset and enabling power.
pub const SAR_I2C_RESET_SETTLE: oer_portable_settle::SettleLimit =
    oer_portable_settle::SettleLimit::constant::<1>();

/// The temperature sensor's device, off: its three words.
pub struct TemperatureDevice<P: RadioPlacement = ChipPlacement> {
    clock_reset: oer_chips_esp32s31_pac::lp_peri_clkrst::LpPericlkrst<P::LpPeri>,
    sensor: oer_chips_esp32s31_pac::tsens::LpTsens<P::Tsens>,
    sar: oer_chips_esp32s31_pac::pmu::PmuSarI2c<P::Pmu>,
}

impl TemperatureDevice {
    /// The device of the generated ownership partition. No MMIO.
    pub(crate) fn new(
        parts: oer_chips_esp32s31_pac::ownership::TemperatureSensorPeripherals,
    ) -> Self {
        Self {
            clock_reset: parts.lp_periclkrst,
            sensor: parts.lp_tsens,
            sar: parts.pmu_sar_i2c,
        }
    }
}

impl<P: RadioPlacement> TemperatureDevice<P> {
    /// The device over a journal's or a test's blocks.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn of_parts(
        clock_reset: oer_chips_esp32s31_pac::lp_peri_clkrst::LpPericlkrst<P::LpPeri>,
        sensor: oer_chips_esp32s31_pac::tsens::LpTsens<P::Tsens>,
        sar: oer_chips_esp32s31_pac::pmu::PmuSarI2c<P::Pmu>,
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
        ops::enable_register_bank(&mut self.sensor);
        ops::set_clock(&mut self.clock_reset, LpTsensClkEn::Enabled);
        ops::enable_phy_readout(&mut self.sensor);
        ops::enable_phy_conversion(&mut self.sensor);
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
        ops::set_power(&mut self.sensor, PowerUp::Enabled);
    }

    /// The switch-off's writes: the sensor's power, its clock, the SAR's
    /// power, the SAR's reset held. The override's last release writes the
    /// first three; the reset held leaves the word as the power-on's first
    /// write begins from. Known values whatever the sensor's state: a
    /// second switch-off writes what the first did.
    fn write_switch_off(&mut self) {
        ops::set_power(&mut self.sensor, PowerUp::Disabled);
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

    /// One reading: [`TemperatureReader::read`].
    ///
    /// # Errors
    ///
    /// The reading's [`SensorFault`].
    pub fn read<W: Wait>(
        &self,
        master: Master<'_, P::I2c>,
        wait: W,
    ) -> Result<Reading, SensorFault<W::Exhausted>> {
        self.reader().read(master, wait)
    }
}

/// The reading of a powered sensor, lent to an operation: made from a
/// [`PoweredTemperature`] (and, for a journal's comparison of a procedure
/// that reads the sensor, from the device taken as powered).
pub struct TemperatureReader<'a, P: RadioPlacement = ChipPlacement> {
    sensor: &'a oer_chips_esp32s31_pac::tsens::LpTsens<P::Tsens>,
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
        ops::read_code(self.sensor)
    }

    /// Rev0 ROM `phy_tsens_temp_read`, whole: the range's DAC read over the
    /// bus, the sensor's code sampled, the temperature computed in that
    /// range, and the range the temperature names written where the range
    /// does not hold it. The vendor writes the range's DAC on every sample
    /// outside the range, even when it selects the same DAC again; so does
    /// this. Each transaction's wait is a copy of `wait`.
    ///
    /// # Errors
    ///
    /// - [`SensorFault::Bus`]: a wait ran out; the fault keeps its byte.
    /// - [`SensorFault::Dac`]: the DAC read from the bus is none of the
    ///   table's; nothing was sampled or written.
    pub fn read<W: Wait>(
        self,
        mut master: Master<'_, P::I2c>,
        wait: W,
    ) -> Result<Reading, SensorFault<W::Exhausted>> {
        let dac = analog_bus::read_field(master.renew(), DAC, wait).map_err(SensorFault::Bus)?;
        let current = if dac == RESET_DAC {
            // The vendor reads its table past its end here; ours primes the
            // first range's DAC (SOURCE: `RESET_DAC`'s). The owner's word,
            // 2026-12-13: the departure is accepted (tasks/671); its pair is
            // `cargo vendor-run pair tsens-temp-read`.
            analog_bus::write_field(master.renew(), TemperatureRange::Dac5.dac_value(), wait)
                .map_err(SensorFault::Bus)?;
            TemperatureRange::Dac5
        } else {
            match TemperatureRange::of_dac(dac) {
                Some(range) => range,
                None => return Err(SensorFault::Dac(dac)),
            }
        };
        let code = ops::read_code(self.sensor);
        let temperature = temperature_from_code(code, current.calibration());
        let next = selected_from(current, code);
        if !current.holds(temperature) {
            analog_bus::write_field(master, next.dac_value(), wait).map_err(SensorFault::Bus)?;
        }
        Ok(Reading {
            temperature,
            sensor_index: current.index(),
            next_dac: next.dac(),
            found_dac: dac,
        })
    }
}

/// A reading: the temperature in the sensor's units, the range it was
/// read in, the DAC the read selected and the DAC it found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reading {
    pub temperature: i16,
    pub sensor_index: u8,
    pub next_dac: u8,
    pub found_dac: u8,
}

/// Why a reading did not end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SensorFault<E> {
    /// A transaction's wait ran out: its byte and exhaustion.
    Bus(analog_bus::Fault<E>),
    /// The DAC read from the bus is none of the table's.
    Dac(u8),
}

/// The sensor's DAC field on its routed byte.
const DAC: AnalogField<Request> = match analog_bus::routed_field(
    analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC,
) {
    Some(field) => field,
    None => panic!("a host serves the field's block"),
};

/// The DAC's reset value: a cold start reaches the first temperature pass
/// with it.
///
/// SOURCE[HIL_OPEN_PHY_COLD_2026_07_28]: rev0 cold start reaches the first
/// baseband temperature pass with DAC 0. SOURCE[ROM_REV0_PHY_TSENS]:
/// `phy_tsens_dac_to_index(0)` returns index 5 for the five-entry table at
/// 0x2f84_d9ec, so following the ROM literally would read out of bounds.
/// SOURCE[VENDOR_ORACLE_OPEN_TEMPERATURE_POWER]: the vendor-to-open handoff
/// writes DAC 5 before its first open temperature sample.
const RESET_DAC: u8 = 0;

/// The DAC `value` in its field, built at compile time.
const fn dac(value: u8) -> FieldValue<Request> {
    match DAC.place(value) {
        Some(placed) => placed,
        None => panic!("the constant fits its analog field"),
    }
}

/// One range of the sensor's table, the 30-byte `phy_tsens_attribute`
/// object at ROM address 0x2f84_d9ec, named by its DAC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemperatureRange {
    Dac5,
    Dac7,
    Dac15,
    Dac11,
    Dac10,
}

impl TemperatureRange {
    /// The range a DAC read from the bus selects, if it is the table's:
    /// the one translation of the field's code.
    pub const fn of_dac(dac: u8) -> Option<Self> {
        match dac {
            5 => Some(Self::Dac5),
            7 => Some(Self::Dac7),
            15 => Some(Self::Dac15),
            11 => Some(Self::Dac11),
            10 => Some(Self::Dac10),
            _ => None,
        }
    }

    /// The range's index in the table.
    pub const fn index(self) -> u8 {
        match self {
            Self::Dac5 => 0,
            Self::Dac7 => 1,
            Self::Dac15 => 2,
            Self::Dac11 => 3,
            Self::Dac10 => 4,
        }
    }

    /// The range's DAC, the field's code.
    pub const fn dac(self) -> u8 {
        match self {
            Self::Dac5 => 5,
            Self::Dac7 => 7,
            Self::Dac15 => 15,
            Self::Dac11 => 11,
            Self::Dac10 => 10,
        }
    }

    /// The range's DAC in its field, built at compile time.
    pub const fn dac_value(self) -> FieldValue<Request> {
        const DAC5: FieldValue<Request> = dac(5);
        const DAC7: FieldValue<Request> = dac(7);
        const DAC15: FieldValue<Request> = dac(15);
        const DAC11: FieldValue<Request> = dac(11);
        const DAC10: FieldValue<Request> = dac(10);
        match self {
            Self::Dac5 => DAC5,
            Self::Dac7 => DAC7,
            Self::Dac15 => DAC15,
            Self::Dac11 => DAC11,
            Self::Dac10 => DAC10,
        }
    }

    /// The range's calibration offset.
    const fn calibration(self) -> i8 {
        match self {
            Self::Dac5 => -2,
            Self::Dac7 => -1,
            Self::Dac15 => 0,
            Self::Dac11 => 1,
            Self::Dac10 => 2,
        }
    }

    /// Whether `temperature` lies in the range, its ends included.
    const fn holds(self, temperature: i16) -> bool {
        let (low, high) = match self {
            Self::Dac5 => (50, 125),
            Self::Dac7 => (20, 100),
            Self::Dac15 => (-10, 80),
            Self::Dac11 => (-30, 50),
            Self::Dac10 => (-40, 20),
        };
        temperature >= low && temperature <= high
    }

    /// `phy_tsens_dac_cal`'s selection: this range while it holds
    /// `temperature`, else the range the temperature names.
    pub const fn selected(self, temperature: i16) -> Self {
        if self.holds(temperature) {
            self
        } else if temperature > 99 {
            Self::Dac5
        } else if temperature > 79 {
            Self::Dac7
        } else if temperature >= -9 {
            Self::Dac15
        } else if temperature < -29 {
            Self::Dac10
        } else {
            Self::Dac11
        }
    }
}

/// The range the read selects after it reads `code` in `found`, the range
/// whose DAC it found: `found` while it holds the temperature `code` gives
/// there, else the range that temperature names (`phy_tsens_dac_cal`).
pub const fn selected_from(found: TemperatureRange, code: u8) -> TemperatureRange {
    found.selected(temperature_from_code(code, found.calibration()))
}

/// The ROM's conversion of a code read in a range of calibration
/// `calibration` to the sensor's units.
pub const fn temperature_from_code(code: u8, calibration: i8) -> i16 {
    // The ROM's 32-bit arithmetic: a byte times 44 and a signed byte times
    // 2 788 cannot wrap.
    let scaled = (code as i32)
        .wrapping_mul(44)
        .wrapping_add((calibration as i32).wrapping_mul(-2_788));
    if scaled > 27_151 {
        250
    } else {
        let temperature = scaled.wrapping_sub(2_052) / 100;
        if temperature < -200 {
            -200
        } else {
            temperature as i16
        }
    }
}

#[cfg(test)]
mod tests;
