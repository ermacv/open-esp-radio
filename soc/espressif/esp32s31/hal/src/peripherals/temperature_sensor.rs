//! What the chip gives its temperature sensor (`ip/espressif/tsens`): what it stands on, as the
//! unit's [`Supply`], and the byte of its range on the analog bus.
//!
//! The sensor is a device beside the analog bus, above the PHY. Its clock and reset are
//! `LP_PERICLKRST.TSENS_CTRL`, and it stands on another device, the analog side
//! ([`SarSide`], `PMU.ANA_PERI_PWR_CTRL`), whose SAR block holds the sensor's
//! range. The split hands both to the composition with the sensor. It is switched on and off, and
//! its waits are held, by the unit's driver (`ip/espressif/tsens/driver`). The reading's procedure
//! (rev0 ROM `phy_tsens_temp_read`) is the PHY's, over
//! [`SensorAccess`](crate::radio::owner::SensorAccess).
//!
//! SOURCE: pinned IDF S31 `regi2c_ctrl_ll.h` (the power and reset edges), rev0 ROM
//! `phy_tsens_temp_read` (the reading).
#![forbid(unsafe_code)]

use oer_portable_bus_byte_registers::{ByteField, FieldValue};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::{self as analog_bus, Request};
use oer_soc_espressif_esp32s31_ip_lp_periclkrst_block::SensorClock;
use oer_soc_espressif_esp32s31_ip_pmu_block::SarSide;
use oer_soc_espressif_esp32s31_pac::analog_i2c;

use oer_ip_espressif_tsens_block::registers::clocks;
use oer_portable_machine_mmio::{At, ChipPlaces, Places, StandsOn};
use oer_soc_espressif_esp32s31_pac::instances;

pub use oer_ip_espressif_tsens_block::{
    Code, Range, Reader, Sensor, ShutSensor, Supplied, Supply, Temperature, TemperatureShift,
};
pub use oer_soc_espressif_esp32s31_ip_pmu_block::SAR_I2C_RESET_SETTLE;

/// The places of the sensor and of what it stands on: the chip's, or a journal's in a test.
pub trait SensorPlaces: Places<At<instances::LpTsens> = <Self as SensorPlaces>::Sensor> {
    /// The placement of the sensor, whose clock runs while its supply's guard lives.
    type Sensor: StandsOn<clocks::Peripheral, SensorClocked>;
}

impl<P: Places> SensorPlaces for P
where
    P::At<instances::LpTsens>: StandsOn<clocks::Peripheral, SensorClocked>,
{
    type Sensor = P::At<instances::LpTsens>;
}

/// The sensor's supply opens its clock, and closes it at its guard's end.
impl StandsOn<clocks::Peripheral, SensorClocked> for At<instances::LpTsens> {}

/// Where the chip's sensor lies.
pub type SensorPlacement = <ChipPlaces as Places>::At<instances::LpTsens>;

/// What the sensor stands on here: its clock and reset, and the analog side.
pub struct SensorSupply<P: SensorPlaces = ChipPlaces> {
    clock: SensorClock<P::At<instances::LpPericlkrst>>,
    side: SarSide<P::At<instances::Pmu>>,
}

/// The sensor of the generated ownership partition and what it stands on. No MMIO.
pub fn parts<P: SensorPlaces>(
    parts: oer_soc_espressif_esp32s31_pac::ownership::TemperatureSensorPeripherals<P>,
) -> (ShutSensor<P::Sensor>, SensorSupply<P>) {
    (
        parts.temperature_control,
        SensorSupply::new(
            SensorClock::new(parts.lp_periclkrst),
            SarSide::new(parts.pmu_sar_i2c),
        ),
    )
}

impl<P: SensorPlaces> SensorSupply<P> {
    /// Over its two devices.
    pub(crate) const fn new(
        clock: SensorClock<P::At<instances::LpPericlkrst>>,
        side: SarSide<P::At<instances::Pmu>>,
    ) -> Self {
        Self { clock, side }
    }

    /// The analog side's power and reset word as the record keeps it: a diagnostic's
    /// reading. Writes nothing.
    pub fn observe_power_word(&self) -> u32 {
        self.side.observe_power_word()
    }
}

impl<P: SensorPlaces> Supply for SensorSupply<P> {
    type Place = P::Sensor;
    type Clocked = SensorClocked;
    type On<'s>
        = SensorOn<'s, P>
    where
        Self: 's;

    fn with_clock(&mut self) -> SensorOn<'_, P> {
        self.clock.open();
        SensorOn {
            supply: self,
            clocked: SensorClocked(()),
        }
    }

    fn on(&mut self, settle: impl FnOnce()) -> SensorOn<'_, P> {
        let on = SensorOn {
            supply: self,
            clocked: SensorClocked(()),
        };
        let SensorSupply { clock, side } = &mut *on.supply;
        side.power_on(settle);
        clock.open();
        clock.pulse_reset();
        on
    }
}

/// The proof that the sensor's clock is open: only [`SensorOn`] has one.
///
/// ```compile_fail,E0603
/// let _forged = oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SensorClocked(());
/// ```
pub struct SensorClocked(());

/// The sensor's clock open. Its end closes the clock, then takes the analog side's power off.
#[must_use = "the clock closes with its guard"]
pub struct SensorOn<'s, P: SensorPlaces = ChipPlaces> {
    supply: &'s mut SensorSupply<P>,
    clocked: SensorClocked,
}

impl<P: SensorPlaces> Supplied for SensorOn<'_, P> {
    type Supply = SensorSupply<P>;
    type Clocked = SensorClocked;

    fn clocked(&self) -> &SensorClocked {
        &self.clocked
    }

    fn supply(&self) -> &SensorSupply<P> {
        self.supply
    }
}

impl<P: SensorPlaces> Drop for SensorOn<'_, P> {
    fn drop(&mut self) {
        self.supply.clock.close();
        self.supply.side.switch_off();
    }
}

/// The sensor's DAC field on its routed byte.
pub(crate) const DAC: ByteField<Request> = match analog_bus::routed_field(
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
