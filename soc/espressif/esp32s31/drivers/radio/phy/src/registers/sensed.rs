//! The powered temperature sensor beside the PHY's registers, and the byte of its range on the analog bus.
#![forbid(unsafe_code)]

use crate::places::PhyPlaces;
use oer_ip_espressif_i2c_ana_mst_block::{self as analog_bus, space::Request};
use oer_portable_bus_byte_registers::{ByteField, FieldValue};
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::WithoutCalibration;
use oer_soc_espressif_esp32s31_hal::{
    analog_i2c, peripherals::temperature_sensor::Code, peripherals::temperature_sensor::Range,
    peripherals::temperature_sensor::Reader,
};

use super::{PhyHardware, access};

/// The PHY's registers lent with the powered temperature sensor beside
/// them: what an operation that reads the sensor is lent.
pub struct SensedHardware<'a, P: PhyPlaces = ChipPlaces, C = WithoutCalibration> {
    pub(crate) hardware: PhyHardware<'a, P, C>,
    pub(crate) sensor: Reader<'a, P::Sensor>,
}

impl<'a, P: PhyPlaces, C> SensedHardware<'a, P, C> {
    /// The registers alone.
    pub fn hardware_mut(&mut self) -> &mut PhyHardware<'a, P, C> {
        &mut self.hardware
    }

    /// `hardware` with the powered sensor's reader beside it.
    pub fn new(hardware: PhyHardware<'a, P, C>, sensor: Reader<'a, P::Sensor>) -> Self {
        Self { hardware, sensor }
    }
}

/// An access that is lent the powered temperature sensor: the sensor's
/// atoms over the access's analog bus.
pub trait SensorAccess: access::SharedPhyAccess {
    /// The sensor's code: one read of its control word.
    fn temperature_code(&self) -> Code;

    /// The sensor's DAC field read over the access's bus, its wait `wait`.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, analog_bus::Fault<W::Exhausted>>;

    /// `range` written over the access's bus, its field alone: one transaction,
    /// its wait `wait`. The reader is told, whatever becomes of the transaction.
    ///
    /// # Errors
    ///
    /// The transaction's fault: its wait ran out.
    fn write_temperature_range<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        range: Range,
        wait: W,
    ) -> Result<(), analog_bus::Fault<W::Exhausted>>;
}

impl<P: PhyPlaces, C> SensorAccess for SensedHardware<'_, P, C> {
    fn temperature_code(&self) -> Code {
        self.sensor.code()
    }

    fn read_temperature_dac<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        wait: W,
    ) -> Result<u8, analog_bus::Fault<W::Exhausted>> {
        analog_bus::read_field(
            access::analog_bus_mut(&mut self.hardware).into_master(),
            DAC,
            wait,
        )
    }

    fn write_temperature_range<W: oer_portable_time_contracts_settle::Wait>(
        &mut self,
        range: Range,
        wait: W,
    ) -> Result<(), analog_bus::Fault<W::Exhausted>> {
        self.sensor.range_is_written();
        analog_bus::write_field(
            access::analog_bus_mut(&mut self.hardware).into_master(),
            placed(range),
            wait,
        )
    }
}

/// The sensor's DAC field on its routed byte.
pub(crate) const DAC: ByteField<Request> =
    match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::routed_field(
        analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC,
    ) {
        Some(field) => field,
        None => panic!("a host serves the field's block"),
    };

/// `range`'s number in its field: the field alone is written, so that the two bits above it stay
/// as the power-on left them (HW_S31_TSENS_BITS_ABOVE_THE_RANGE_20261225).
pub(crate) const fn placed(range: Range) -> FieldValue<Request> {
    macro_rules! fits {
        ($range:expr) => {
            match DAC.place($range.dac()) {
                Some(placed) => placed,
                None => panic!("a range's number fits its field"),
            }
        };
    }
    const TO_125: FieldValue<Request> = fits!(Range::To125);
    const TO_100: FieldValue<Request> = fits!(Range::To100);
    const TO_80: FieldValue<Request> = fits!(Range::To80);
    const TO_50: FieldValue<Request> = fits!(Range::To50);
    const TO_20: FieldValue<Request> = fits!(Range::To20);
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
