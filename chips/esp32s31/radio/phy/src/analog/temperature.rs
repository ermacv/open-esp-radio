//! The ESP32-S31 PHY's temperature sensor: rev0 ROM `phy_tsens_temp_read`
//! at `0x2f82_5eec`, its callback target `phy_tsens_temp_read_local` at
//! `0x2f82_5f1e`, and the conversion helpers at `0x2f82_5de4..0x2f82_5ecc`,
//! as one procedure ([`temperature`]). The outer function's indirect call
//! and stores through `g_phyFuns` and `phy_param` are ABI plumbing, not part
//! of the radio algorithm.
//!
//! The sensor's range is not set by a registration: `phy_set_tsens_range`,
//! the one reader of `phy_param[22]` (+4; Blobray `field-accesses --offset
//! 22 --width 1`, pins `esp32s31/libphy` and `esp32s31/rom`), is reached
//! only through the ROM's function table (`phy_get_romfunc_addr`) and is
//! none of the functions the registration's vendor run enters
//! (oer-notes/research/671-registration-path-table-2026-12-13.md,
//! section 3). Nothing here reads that cell.
//!
//! The sensor is a device above the PHY (`hal::peripherals::temperature_sensor`):
//! its owner powers it and lends the powered sensor to each operation that
//! reads it. This procedure runs over that loan's atoms (the code, the DAC
//! field's read and write over the bus) and needs no RF open: any
//! operation lent the powered sensor and the bus may call it.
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
pub use procedure::{TemperatureRange, selected_from};

/// A temperature read: the temperature, the range it was read in, the DAC it left the sensor at, and the DAC it found on the bus (zero,
/// the reset value, before the read primed the first range's).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTemperatureOutcome {
    pub temperature: i16,
    pub sensor_range: TemperatureRange,
    pub next_dac: u8,
    pub found_dac: u8,
}

/// Exact arithmetic of ROM `phy_code_to_temp`.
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
            // Within -200 to 250: its low halfword is all of it.
            crate::calibration::math::low_i16(temperature)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::temperature_from_code;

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
                temperature_from_code(code, calibration),
                temperature,
                "{code} {calibration}"
            );
        }
    }
}
