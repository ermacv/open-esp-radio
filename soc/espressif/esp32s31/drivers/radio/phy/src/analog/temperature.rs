//! The ESP32-S31 PHY's temperature sensor: rev0 ROM `phy_tsens_temp_read`
//! at `0x2f82_5eec`, its callback target `phy_tsens_temp_read_local` at
//! `0x2f82_5f1e`, and the conversion helpers at `0x2f82_5de4..0x2f82_5ecc`,
//! as one procedure ([`temperature`]). The outer function's indirect call
//! and stores through `g_phyFuns` and `phy_param` are ABI plumbing, not part
//! of the radio algorithm.
//!
//! The sensor's range is not set by a registration: `phy_set_tsens_range`,
//! the one reader of `phy_param[22]`, is reached only through the ROM's
//! function table and is none of the functions the vendor's registration
//! enters (BLOB_LIBPHY_PHY_PARAM_READERS_20261213). Nothing here reads that
//! cell.
//!
//! The sensor is a device above the PHY (`ip/espressif/tsens`):
//! its owner powers it, waits until it can be read and lends it to each
//! operation that reads it. This procedure runs over that loan's atoms (the code, the DAC
//! field's read and write over the bus) and needs no RF open: any
//! operation lent the powered sensor and the bus may call it.
//!
//! A DAC outside the sensor's table is the hardware's fault instead of the
//! ROM's out-of-bounds default index: none stands behind the sensor's
//! power-on (HW_S31_TSENS_RANGE_BEHIND_POWER_ON_20261225).

#[cfg(test)]
mod journal_tests;
mod procedure;

use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{Code, Range, Temperature};
pub use procedure::selected_from;
pub(crate) use procedure::temperature;

/// A temperature read: the temperature, the range it was read in, and the range it left the
/// sensor in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTemperatureOutcome {
    pub temperature: Temperature,
    pub sensor_range: Range,
    pub next_range: Range,
}

/// Exact arithmetic of ROM `phy_code_to_temp`: the ROM's formula, without the eFuse's correction
/// of the part. It is the number that the vendor's PHY compares and calibrates by, and no exact
/// temperature of the die: the correction is 7.6 degrees on one of our boards, and the formula of
/// ESP-IDF's driver parts from this one by a degree at some codes.
///
/// SOURCE(esp32s31): ESP_IDF_B30AD8BA_TSENS_CELSIUS.
pub const fn temperature_from_code(code: Code, range: Range) -> Temperature {
    temperature_at(code, range.offset())
}

/// The formula at an offset of any range.
const fn temperature_at(code: Code, calibration: i8) -> Temperature {
    // The ROM's 32-bit arithmetic: a byte times 44 and a signed byte times
    // 2 788 cannot wrap.
    let scaled = (code.get() as i32)
        .wrapping_mul(44)
        .wrapping_add((calibration as i32).wrapping_mul(-2_788));
    let celsius = if scaled > 27_151 {
        250
    } else {
        let temperature = scaled.wrapping_sub(2_052) / 100;
        if temperature < -200 {
            -200
        } else {
            // Within -200 to 250: its low halfword is all of it.
            crate::calibration::math::low_i16(temperature)
        }
    };
    Temperature::from_celsius(celsius)
}

#[cfg(test)]
mod tests {
    use super::{Code, Temperature, temperature_at};

    /// `phy_code_to_temp`'s two clamps: a scaled code past 27 151 reads
    /// 250, a temperature below −200 reads −200. At each clamp's own edge
    /// the clamped and the computed value are equal (27 151 computes 250,
    /// −200 computes −200), so `>=` for `>` and `<=` for `<` are the same
    /// function.
    #[test]
    fn the_conversion_clamps_at_the_vendor_s_two_ends() {
        for (code, calibration, temperature) in [
            // 0 × 44 − 10 × −2 788 = 27 880: past the top, clamped.
            (0, -10, 250),
            // 7 × 44 − 9 × −2 788 = 25 400: (25 400 − 2 052) / 100.
            (7, -9, 233),
            // 0 × 44 + 127 × −2 788: far below the bottom, clamped.
            (0, 127, -200),
            // 0 × 44 + 7 × −2 788 = −19 516: −215 computed, clamped.
            (0, 7, -200),
            // 0 × 44 + 6 × −2 788 = −16 728: (−16 728 − 2 052) / 100.
            (0, 6, -187),
        ] {
            assert_eq!(
                temperature_at(Code::new(code), calibration),
                Temperature::from_celsius(temperature),
                "{code} {calibration}"
            );
        }
    }
}
