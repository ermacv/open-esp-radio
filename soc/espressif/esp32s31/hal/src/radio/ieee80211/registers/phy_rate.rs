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

/// The signed-byte dBm noise floor of a quarter-dB result.
///
/// SOURCE: complete `libpp[wdev.o]::wDev_GetNoiseFloor` consumes the
/// quarter-dB ROM result, adds two, shifts by two and stores a byte.
pub(crate) const fn quarter_db_to_dbm(quarter_db: i32) -> i8 {
    ((quarter_db + 2) >> 2) as i8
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

    /// Read the current hardware noise floor as the signed byte used by MAC
    /// rate control.
    ///
    /// SOURCE: complete rev0 ROM `phy_read_hw_noisefloor` at
    /// `0x2f82_7d72`, size `0x1a`, reads `0x2010_708c[11:0]` and performs the
    /// first arithmetic divide by four. Complete
    /// `libpp[wdev.o]::wDev_GetNoiseFloor`, size `0x36`, applies
    /// `(quarter_db + 2) >> 2` and retains the result as a signed byte.
    pub fn read_noise_floor_dbm(&self) -> i8 {
        quarter_db_to_dbm(self.read_noise_floor_quarter_db())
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
