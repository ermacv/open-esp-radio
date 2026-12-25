//! Rev0 ROM `phy_tsens_temp_read`, whole: the sensor's DAC read, its code
//! sampled, the temperature computed in its range, and the range's DAC
//! written when the temperature lies outside it.
//!
//! The table of the ranges is the sensor's unit's (`Range`), so the DAC this procedure writes is
//! one of them and no write can refuse. A DAC read from
//! the bus that is none of the table's is the hardware's
//! ([`PhyFault`]); zero, the reset value, is primed to the
//! first range's as the vendor-to-open handoff does.

use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::{
    peripherals::temperature_sensor::Range, system::owner::SensorAccess,
};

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

/// `phy_tsens_dac_cal`'s selection: `found` while it holds `temperature`, else the range the
/// temperature names.
const fn selected(found: Range, temperature: i16) -> Range {
    if found.holds(temperature) {
        found
    } else if temperature > 99 {
        Range::To125
    } else if temperature > 79 {
        Range::To100
    } else if temperature >= -9 {
        Range::To80
    } else if temperature < -29 {
        Range::To20
    } else {
        Range::To50
    }
}

/// The range the read selects after it reads `code` in `found`, the range
/// whose DAC it found: `found` while it holds the temperature `code` gives
/// there, else the range that temperature names (`phy_tsens_dac_cal`).
/// [`temperature`] writes it where it is another than `found`.
pub const fn selected_from(found: Range, code: u8) -> Range {
    selected(found, temperature_from_code(code, found.offset()))
}

/// The longest the temperature read waits: the DAC's read, the reset
/// DAC's write and the range's write.
#[cfg(test)]
pub(crate) const TEMPERATURE_BOUND: oer_portable_time_values::Duration =
    crate::wait::bound::total([(
        crate::analog::i2c::COMMAND_WAITS + 2 * crate::analog::i2c::FIELD_WRITE_WAITS,
        crate::wait::poll::OBSERVATION.limit(),
    )]);

/// Rev0 ROM `phy_tsens_temp_read`, whole. The vendor writes the range's
/// DAC on every sample outside the range, even when it selects the same
/// DAC again; so does this.
///
/// # Errors
///
/// - [`PhyFault`]: a wait ran out; the record keeps its byte and
///   `site`.
/// - [`PhyFault`]: the DAC read from the bus is none of the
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
               fault: oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault<_>| {
        crate::analog::i2c::bus_fault(record, site, fault.address)
    };
    let dac = registers
        .read_temperature_dac(wait())
        .map_err(|fault| bus(record, fault))?;
    let current = if dac == RESET_DAC {
        // The vendor reads its table past its end here; ours primes the
        // first range's DAC (SOURCE: `RESET_DAC`'s). The owner's word,
        // 2026-12-13: the departure is accepted; its pair is
        // `cargo vendor-run pair tsens-temp-read`.
        registers
            .write_temperature_range(Range::To125, wait())
            .map_err(|fault| bus(record, fault))?;
        Range::To125
    } else {
        match Range::of_dac(dac) {
            Some(range) => range,
            None => {
                record.exhausted(site, Transaction::TemperatureDac(dac));
                return Err(PhyFault);
            }
        }
    };
    let code = registers.temperature_code();
    let temperature = temperature_from_code(code, current.offset());
    let next = selected_from(current, code);
    if !current.holds(temperature) {
        registers
            .write_temperature_range(next, wait())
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
        assert_eq!(selected_from(Range::To80, 0), Range::To50);
        assert_eq!(selected_from(Range::To50, 0), Range::To20);
        // A code whose temperature the range holds keeps it: 50 is
        // (50 * 44 - 2_052) / 100 = 1 °C in DAC 15's range.
        assert_eq!(selected_from(Range::To80, 50), Range::To80);
    }

    /// `phy_tsens_dac_cal`'s selection at each of its four thresholds, from
    /// both sides, from a range that does not hold the temperature.
    #[test]
    fn the_selection_turns_at_the_vendor_s_four_thresholds() {
        for (from, temperature, wanted) in [
            (Range::To20, 100, Range::To125),
            (Range::To20, 99, Range::To100),
            (Range::To20, 80, Range::To100),
            (Range::To20, 79, Range::To80),
            (Range::To125, -9, Range::To80),
            (Range::To125, -10, Range::To50),
            (Range::To125, -29, Range::To50),
            (Range::To125, -30, Range::To20),
        ] {
            assert!(!from.holds(temperature), "{from:?} {temperature}");
            assert_eq!(
                super::selected(from, temperature),
                wanted,
                "{from:?} {temperature}"
            );
        }
    }
}
