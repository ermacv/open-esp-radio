//! The ESP32-S31 PHY's temperature sensor: rev0 ROM `phy_tsens_temp_read`
//! at `0x2f82_5eec`, its callback target `phy_tsens_temp_read_local` at
//! `0x2f82_5f1e`, and the conversion helpers at `0x2f82_5de4..0x2f82_5ecc`,
//! as one procedure ([`temperature`]). The outer function's indirect call
//! and stores through `g_phyFuns` and `phy_param` are ABI plumbing, not part
//! of the radio algorithm.
//!
//! A DAC outside the sensor's table is the hardware's fault instead of the
//! ROM's out-of-bounds default index. The reset value zero is handled
//! apart: a cold start on hardware observed it before the first baseband
//! temperature pass, and the vendor-oracle handoff primes the same field to
//! the first ROM range (DAC 5) before entering the open channel graph.

#[cfg(test)]
mod journal_tests;
mod procedure;

#[cfg(test)]
pub(crate) use procedure::TEMPERATURE_BOUND;
pub(crate) use procedure::temperature;

/// A temperature read: the temperature, the index of the range it was read
/// in, the DAC it left the sensor at, and the DAC it found on the bus (zero,
/// the reset value, before the read primed the first range's).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTemperatureOutcome {
    pub temperature: i16,
    pub sensor_index: u8,
    pub next_dac: u8,
    pub found_dac: u8,
}

/// Exact arithmetic of ROM `phy_code_to_temp`.
pub const fn temperature_from_code(code: u8, calibration: i8) -> i16 {
    let scaled = (code as i32) * 44 + (calibration as i32) * -2_788;
    if scaled > 27_151 {
        250
    } else {
        let temperature = (scaled - 2_052) / 100;
        if temperature < -200 {
            -200
        } else {
            temperature as i16
        }
    }
}
