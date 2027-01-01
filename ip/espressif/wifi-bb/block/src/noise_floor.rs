//! The measurement of the noise at the receiver.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::registers::NoiseFloor;

/// The power of the noise at the receiver, as the baseband estimates it.
///
/// It is low in the first seconds of a boot: -96 dBm at the first read, 5 to 7 dB
/// more some ten seconds later, and steady from then on, through a move, frames and
/// a new start of the radio. SOURCE(esp32s31): HW_WIFI_NOISE_FLOOR_SETTLES_20261226.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoiseLevel(i8);

impl NoiseLevel {
    /// The floor of the measurement's `code`, sixteenths of a dB below 0 dBm, to a
    /// whole dBm by the vendor's two steps: down to a quarter, then to the nearest.
    /// A floor under what a signed octet holds, which no receiver has, is its least.
    ///
    /// SOURCE(esp32s31): complete rev0 ROM `phy_read_hw_noisefloor` subtracts `0x1000` from
    /// the twelve-bit field unconditionally and shifts by two; complete
    /// `libpp[wdev.o]::wDev_GetNoiseFloor` consumes that result, adds two, shifts by
    /// two and stores a byte.
    #[optimize(speed)] const fn of_code(code: U32<12>) -> Self {
        let sixteenths = code.get().cast_signed().saturating_sub(0x1000);
        let quarters = sixteenths >> 2;
        let dbm = quarters.saturating_add(2) >> 2;
        Self(if dbm < i8::MIN as i32 {
            i8::MIN
        } else {
            dbm.to_le_bytes()[0].cast_signed()
        })
    }

    /// In dBm.
    #[must_use]
    pub const fn dbm(self) -> i8 {
        self.0
    }
}

impl<P: Placement> NoiseFloor<P> {
    /// The noise floor as it stands: a read that changes nothing, and waits for nothing.
    ///
    /// SOURCE(esp32s31): complete rev0 ROM `phy_read_hw_noisefloor` at `0x2f82_7d72`, size `0x1a`,
    /// reads `0x2010_708c[11:0]` and performs the first arithmetic divide by four; the vendor's rate
    /// control (`libpp[trc.o]::rcUpSched`, `libpp[trc.o]::rcLowerSched`) reads it so as it decides.
    #[must_use]
    #[optimize(speed)] pub fn level(&self) -> NoiseLevel {
        NoiseLevel::of_code(
            self.read_noise_floor_measurement()
                .signed_sixteenth_db_code(),
        )
    }
}

#[cfg(test)]
mod tests;
