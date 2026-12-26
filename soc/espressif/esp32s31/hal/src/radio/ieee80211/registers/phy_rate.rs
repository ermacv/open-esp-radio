//! Wi-Fi-owned PHY words: the low-rate receive gate and the noise-floor
//! measurement.
//!
//! Only Wi-Fi touches these words, so they belong to the Wi-Fi register set
//! and need no shared radio lease.

use super::{MacPlacement, WifiRadioRegisters};

/// The signed quarter-dB noise floor of the measurement's twelve-bit code.
///
/// SOURCE: complete rev0 ROM `phy_read_hw_noisefloor` subtracts `0x1000`
/// from the twelve-bit field unconditionally and shifts by two.
pub(crate) const fn decode_noise_floor_quarter_db(raw_low_twelve: u16) -> i32 {
    let signed_sixteenth_db = raw_low_twelve as i32 - 0x1000;
    signed_sixteenth_db >> 2
}

/// The power of the noise at the receiver, as the baseband estimates it.
///
/// It is low in the first seconds of a boot: -96 dBm at the first read, 5 to 7 dB
/// more some ten seconds later, and steady from then on, through a move, frames and
/// a new start of the radio. SOURCE: HW_WIFI_NOISE_FLOOR_SETTLES_20261226.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoiseFloor(i8);

impl NoiseFloor {
    /// The floor of a quarter-dB result, to the nearest whole dBm. A result under
    /// what a signed octet holds, which no receiver has, is its least.
    ///
    /// SOURCE: complete `libpp[wdev.o]::wDev_GetNoiseFloor` consumes the
    /// quarter-dB ROM result, adds two, shifts by two and stores a byte.
    pub(crate) const fn of_quarter_db(quarter_db: i32) -> Self {
        let dbm = quarter_db.saturating_add(2) >> 2;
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

impl<M: MacPlacement, S> WifiRadioRegisters<M, S> {
    /// Enable or disable the complete three-edge PHY low-rate path.
    ///
    /// SOURCE: complete rev0 ROM `phy_enable_low_rate` at `0x2f82_5210`
    /// and `phy_disable_low_rate` at `0x2f82_5230`, both size `0x20`.
    /// The two primary-word bits remain separate RMWs exactly as in ROM.
    ///
    /// They lie in `WIFI_BB_BRX`, which answers with `WifiApb` alone
    /// (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226). Wi-Fi's module holds it
    /// wherever these registers can be reached: a MAC is lent inside Wi-Fi's level
    /// ([`WifiOff::on`](crate::radio::ieee80211::client::WifiOff::on)) and nowhere else.
    pub fn configure_phy_low_rate(&mut self, state: crate::types::PhyLowRate) {
        let rate = &mut self.baseband_rx;
        rate.modify_low_rate_primary_control(|w| {
            w.set_low_rate_enable_first(state);
        });
        rate.modify_low_rate_primary_control(|w| {
            w.set_low_rate_enable_second(state);
        });
        rate.modify_low_rate_secondary_control(|w| {
            w.set_low_rate_enable(state);
        });
    }

    /// The noise floor as it stands: a read that changes nothing, and waits for
    /// nothing.
    ///
    /// SOURCE: complete rev0 ROM `phy_read_hw_noisefloor` at
    /// `0x2f82_7d72`, size `0x1a`, reads `0x2010_708c[11:0]` and performs the
    /// first arithmetic divide by four; the vendor's rate control
    /// (`libpp[trc.o]::rcUpSched`, `libpp[trc.o]::rcLowerSched`) reads it so as it decides.
    pub fn noise_floor(&self) -> NoiseFloor {
        NoiseFloor::of_quarter_db(self.read_noise_floor_quarter_db())
    }

    /// Read the exact signed quarter-dB result returned by complete rev0 ROM
    /// `phy_read_hw_noisefloor`.
    pub fn read_noise_floor_quarter_db(&self) -> i32 {
        decode_noise_floor_quarter_db(self.noise_floor_code())
    }

    /// The same non-destructive field read as rate control, with its native code retained.
    pub fn noise_floor_snapshot(&self) -> (u16, i32) {
        let raw = self.noise_floor_code();
        (raw, decode_noise_floor_quarter_db(raw))
    }

    /// The measurement's signed sixteenth-dB twelve-bit code.
    fn noise_floor_code(&self) -> u16 {
        (self
            .baseband
            .read_noise_floor_measurement()
            .signed_sixteenth_db_code())
        .to_u16()
    }
}

#[cfg(test)]
mod tests;
