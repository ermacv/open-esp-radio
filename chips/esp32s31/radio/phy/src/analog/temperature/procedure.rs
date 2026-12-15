//! Rev0 ROM `phy_tsens_temp_read`, whole: the sensor's DAC read, its code
//! sampled, the temperature computed in its range, and the range's DAC
//! written when the temperature lies outside it.
//!
//! The table's DACs are the sensor device's DAC codes built in const items
//! (`SensorDac`): the DAC this procedure writes is one of them, so no write
//! can refuse. A DAC read from
//! the bus that is none of the table's is the hardware's
//! ([`PhyFault::TemperatureDac`]); zero, the reset value, is primed to the
//! first range's as the vendor-to-open handoff does.

use oer_chips_esp32s31_hal::{
    peripherals::temperature_sensor::SensorDac, system::owner::SensorAccess,
};
use oer_portable_settle::SettleCounter;

use super::{PhyTemperatureOutcome, temperature_from_code};
use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    wait::{Polled, WaitTally, poll::observed},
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

    /// The range's index in the table: the word the probes' record carries.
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

    /// The range's DAC as the sensor's DAC code, built at compile time.
    const fn dac_value(self) -> SensorDac {
        const DAC5: SensorDac = match SensorDac::new(5) {
            Some(code) => code,
            None => panic!("the table's DAC fits its field"),
        };
        const DAC7: SensorDac = match SensorDac::new(7) {
            Some(code) => code,
            None => panic!("the table's DAC fits its field"),
        };
        const DAC15: SensorDac = match SensorDac::new(15) {
            Some(code) => code,
            None => panic!("the table's DAC fits its field"),
        };
        const DAC11: SensorDac = match SensorDac::new(11) {
            Some(code) => code,
            None => panic!("the table's DAC fits its field"),
        };
        const DAC10: SensorDac = match SensorDac::new(10) {
            Some(code) => code,
            None => panic!("the table's DAC fits its field"),
        };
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
    const fn selected(self, temperature: i16) -> Self {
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
/// [`temperature`] writes it where it is another than `found`.
pub const fn selected_from(found: TemperatureRange, code: u8) -> TemperatureRange {
    found.selected(temperature_from_code(code, found.calibration()))
}

/// The longest the temperature read waits: the DAC's read, the reset
/// DAC's write and the range's write.
#[cfg(test)]
pub(crate) const TEMPERATURE_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        (crate::analog::i2c::COMMAND_WAITS + 2 * crate::analog::i2c::FIELD_WRITE_WAITS)
            * crate::wait::poll::OBSERVATION_MICROS,
    );

/// Rev0 ROM `phy_tsens_temp_read`, whole. The vendor writes the range's
/// DAC on every sample outside the range, even when it selects the same
/// DAC again; so does this.
///
/// # Errors
///
/// - [`PhyFault::AnalogBus`]: a wait ran out; the record keeps its byte and
///   `site`.
/// - [`PhyFault::TemperatureDac`]: the DAC read from the bus is none of the
///   table's; the record keeps the code and `site`, and nothing was
///   sampled or written.
pub(crate) fn temperature<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SensorAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyTemperatureOutcome, PhyFault> {
    let wait = || observed(counter, Polled::BusCommand);
    let bus = |record: &mut PhyRecord,
               fault: oer_chips_esp32s31_hal::peripherals::analog_bus::Fault<_>| {
        crate::analog::i2c::bus_fault(record, site, fault.address)
    };
    let dac = registers
        .read_temperature_dac(wait())
        .map_err(|fault| bus(record, fault))?;
    let current = if dac == RESET_DAC {
        // The vendor reads its table past its end here; ours primes the
        // first range's DAC (SOURCE: `RESET_DAC`'s). The owner's word,
        // 2026-12-13: the departure is accepted (tasks/671); its pair is
        // `cargo vendor-run pair tsens-temp-read`.
        registers
            .write_temperature_dac(TemperatureRange::Dac5.dac_value(), wait())
            .map_err(|fault| bus(record, fault))?;
        TemperatureRange::Dac5
    } else {
        match TemperatureRange::of_dac(dac) {
            Some(range) => range,
            None => {
                record.exhausted(site, Transaction::TemperatureDac(dac));
                return Err(PhyFault::TemperatureDac);
            }
        }
    };
    let code = registers.temperature_code();
    let temperature = temperature_from_code(code, current.calibration());
    let next = selected_from(current, code);
    if !current.holds(temperature) {
        registers
            .write_temperature_dac(next.dac_value(), wait())
            .map_err(|fault| bus(record, fault))?;
    }
    Ok(PhyTemperatureOutcome {
        temperature,
        sensor_range: current,
        next_dac: next.dac(),
        found_dac: dac,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The selection from a range and a code: the range while it holds
    /// the code's temperature there, else the one that temperature names.
    /// Code 0 is −20 °C in DAC 15's range (calibration 0) and −48 °C in
    /// DAC 11's (calibration 1): neither holds it.
    #[test]
    fn the_selection_is_from_the_range_found_and_the_code() {
        assert_eq!(
            selected_from(TemperatureRange::Dac15, 0),
            TemperatureRange::Dac11
        );
        assert_eq!(
            selected_from(TemperatureRange::Dac11, 0),
            TemperatureRange::Dac10
        );
        // A code whose temperature the range holds keeps it: 50 is
        // (50 * 44 - 2_052) / 100 = 1 °C in DAC 15's range.
        assert_eq!(
            selected_from(TemperatureRange::Dac15, 50),
            TemperatureRange::Dac15
        );
    }

    /// The ranges are the vendor's table: each DAC selects its own range,
    /// and the selection outside a range follows `phy_tsens_dac_cal`.
    #[test]
    fn the_ranges_are_the_vendors_table() {
        for (dac, index) in [(5, 0), (7, 1), (15, 2), (11, 3), (10, 4)] {
            let range = TemperatureRange::of_dac(dac).expect("a table DAC");
            assert_eq!((range.dac(), range.index()), (dac, index));
            assert_eq!(range.dac_value().code(), dac);
        }
        for dac in [0, 1, 4, 6, 8, 9, 12, 13, 14, 16, 0xff] {
            assert_eq!(TemperatureRange::of_dac(dac), None);
        }
        assert_eq!(
            TemperatureRange::Dac15.selected(100),
            TemperatureRange::Dac5
        );
        assert_eq!(TemperatureRange::Dac15.selected(81), TemperatureRange::Dac7);
        assert_eq!(TemperatureRange::Dac5.selected(-9), TemperatureRange::Dac15);
        assert_eq!(
            TemperatureRange::Dac5.selected(-30),
            TemperatureRange::Dac10
        );
        assert_eq!(
            TemperatureRange::Dac5.selected(-29),
            TemperatureRange::Dac11
        );
        assert_eq!(TemperatureRange::Dac5.selected(50), TemperatureRange::Dac5);
        assert_eq!(TemperatureRange::Dac5.selected(125), TemperatureRange::Dac5);
        assert_eq!(
            TemperatureRange::Dac10.selected(-40),
            TemperatureRange::Dac10
        );
    }

    /// ROM `phy_tsens_attribute` at 0x2f84_d9ec, written out here: each
    /// range's DAC, index, calibration offset and two ends.
    const TABLE: [(TemperatureRange, u8, u8, i8, i16, i16); 5] = [
        (TemperatureRange::Dac5, 5, 0, -2, 50, 125),
        (TemperatureRange::Dac7, 7, 1, -1, 20, 100),
        (TemperatureRange::Dac15, 15, 2, 0, -10, 80),
        (TemperatureRange::Dac11, 11, 3, 1, -30, 50),
        (TemperatureRange::Dac10, 10, 4, 2, -40, 20),
    ];

    /// Each range holds its two ends and the temperature beside each inside,
    /// and not the one beside each outside.
    #[test]
    fn each_range_is_the_vendor_s_row_and_holds_its_ends() {
        for (range, dac, index, calibration, low, high) in TABLE {
            assert_eq!(
                (range.dac(), range.index(), range.calibration()),
                (dac, index, calibration),
                "{range:?}"
            );
            for inside in [low, low + 1, high - 1, high] {
                assert!(range.holds(inside), "{range:?} {inside}");
            }
            for outside in [low - 1, high + 1] {
                assert!(!range.holds(outside), "{range:?} {outside}");
            }
        }
    }

    /// `phy_tsens_dac_cal`'s selection at each of its four thresholds, from
    /// both sides, from a range that does not hold the temperature.
    #[test]
    fn the_selection_turns_at_the_vendor_s_four_thresholds() {
        for (from, temperature, selected) in [
            (TemperatureRange::Dac10, 100, TemperatureRange::Dac5),
            (TemperatureRange::Dac10, 99, TemperatureRange::Dac7),
            (TemperatureRange::Dac10, 80, TemperatureRange::Dac7),
            (TemperatureRange::Dac10, 79, TemperatureRange::Dac15),
            (TemperatureRange::Dac5, -9, TemperatureRange::Dac15),
            (TemperatureRange::Dac5, -10, TemperatureRange::Dac11),
            (TemperatureRange::Dac5, -29, TemperatureRange::Dac11),
            (TemperatureRange::Dac5, -30, TemperatureRange::Dac10),
        ] {
            assert!(!from.holds(temperature), "{from:?} {temperature}");
            assert_eq!(
                from.selected(temperature),
                selected,
                "{from:?} {temperature}"
            );
        }
    }
}
