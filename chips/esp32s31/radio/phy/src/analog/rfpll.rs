//! Event-driven ESP32-S31 RFPLL frequency programming.
//!
//! The reference is the pinned archive graph rooted at
//! `phy_set_rf_freq_offset_new`. Its `phy_set_rfpll_freq_new` repeats rev0 ROM
//! `phy_set_rfpll_freq` through `phy_rfpll_set_freq`, `phy_write_rfpll_sdm`,
//! `phy_restart_cal`, `phy_wait_rfpll_cal_end` and `phy_read_pll_cap`, then
//! tail-calls the archive capacitor search `phy_rfpll_cap_init_cal_new`
//! instead of ROM `phy_rfpll_cap_init_cal`. The table-selected channel path is
//! `phy_set_channel_rfpll_freq_new`; its `phy_freq_set_reg` is a ROM jump to
//! `phy_nrx_freq_set`.
//!
//! The vendor busy-waits through synchronous PHY-I2C calls, delays inside two
//! loops and prints after a missed lock deadline. Rust exposes every I2C
//! transaction and timer interval as an identity-bound external completion.
//! A missed lock remains ordinary outcome data.

/// Return the exact RF-calibration data version of the pinned archive's
/// `phy_get_rf_cal_version`.
#[inline]
pub const fn phy_get_rf_cal_version() -> u32 {
    102
}

use crate::analog::i2c::analog_i2c;
use oer_chips_esp32s31_hal::layouts::PhyRfpllSdmCodeEncoded;

mod procedure;
#[cfg(test)]
pub(crate) use procedure::{
    FREQUENCY_READY_SAMPLES, SET_FREQUENCY_BOUND, SET_TABLE_FREQUENCY_BOUND,
};
pub(crate) use procedure::{TableFrequency, set_frequency, set_table_frequency, table_frequency};

pub(crate) const LOCK_ATTEMPTS: u8 = 100;
/// Capacitor-status samples one search direction permits.
pub const CAP_SEARCH_SAMPLES_PER_DIRECTION: u8 = 30;
/// Direction-specific boundary statuses which end one search direction early.
const CAP_SEARCH_BOUNDARIES: u8 = 2;
/// Two-bit capacitor-search statuses.
const CAP_STATUS_ACCEPTED: u8 = 0;
const CAP_STATUS_INCREASE: u8 = 1;
const CAP_STATUS_DECREASE: u8 = 2;

/// A programmable RFPLL capacitor code: nine bits, the low byte at
/// `RFPLL_CAPACITOR_LOW` and bit 8 in `RFPLL_CAPACITOR_HIGH`.
///
/// SOURCE(esp32s31): rev0 ROM `phy_write_pll_cap` clamps a negative request to
/// zero, writes the low byte, then writes `cap >> 8` through
/// `phy_i2c_writeReg_Mask(0x62, 0x02, 6, 6)` without masking the value, so a
/// code above `0x1ff` leaks into bit 7 of that byte,
/// `RFPLL_INITIAL_CONFIGURATION_HIGH`. The pinned archive search
/// `phy_rfpll_cap_init_cal_new` does not bound its upward candidates, so an
/// initial capacitor of `0x1e2` or more reaches that leak. The archive also
/// averages the requested sixteen-bit candidates, including downward ones
/// wrapped below zero that ROM programs as zero, so an initial capacitor
/// below 30 can average far above `0x1ff`. Production never writes the
/// neighboring field: the code is bounded here, an upward search ends at the
/// bound as if its samples were exhausted, and both searches average the
/// codes actually programmed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfpllCapacitorCode(u16);

impl RfpllCapacitorCode {
    /// The largest nine-bit code.
    pub const MAX: u16 = 0x1ff;

    /// The code `value`, or `None` above [`Self::MAX`].
    pub const fn new(value: u16) -> Option<Self> {
        if value <= Self::MAX {
            Some(Self(value))
        } else {
            None
        }
    }

    /// The code a signed search request programs: ROM clamps a negative
    /// request to zero; a request above [`Self::MAX`] is not programmable.
    pub const fn from_request(requested: i16) -> Option<Self> {
        if requested < 0 {
            Some(Self(0))
        } else {
            Self::new(requested as u16)
        }
    }

    /// The code a search candidate programs; a downward candidate wrapped
    /// below zero programs zero. The searches keep every candidate within
    /// [`Self::MAX`], and the average of codes is a code.
    pub const fn programmed(candidate: u16) -> Self {
        match Self::from_request(candidate as i16) {
            Some(code) => code,
            None => Self(Self::MAX),
        }
    }

    /// The code as a number.
    pub const fn get(self) -> u16 {
        self.0
    }

    /// The low byte, for `RFPLL_CAPACITOR_LOW`.
    pub const fn low_byte(self) -> u8 {
        self.0.to_le_bytes()[0]
    }

    /// Bit 8, for the one-bit `RFPLL_CAPACITOR_HIGH`.
    pub const fn high_bit(self) -> u8 {
        self.0.to_le_bytes()[1]
    }

    /// Bit 8 in `RFPLL_CAPACITOR_HIGH`: one of the one-bit field's two
    /// values.
    pub const fn high_field(self) -> oer_chips_esp32s31_hal::radio::phy::i2c::Placed {
        if self.high_bit() == 0 {
            placed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 0)
        } else {
            placed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 1)
        }
    }
}

/// SDM bytes `phy_write_rfpll_sdm` programs, least significant first. The ROM
/// also stores bit 27 into a fifth byte of its caller's scratch buffer, which
/// neither `phy_write_rfpll_sdm` nor any caller reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfpllSdmImage {
    bytes: [u8; 4],
}

impl RfpllSdmImage {
    pub const fn bytes(self) -> [u8; 4] {
        self.bytes
    }

    /// The low three SDM bits as `SDM.LOW` holds them: the layout's `LOW`
    /// is bits 2:0 of the code and the analog field bits 2:0 of its byte, so
    /// the byte is the field's value in place (checked below).
    pub const fn low(self) -> oer_chips_esp32s31_hal::radio::phy::i2c::Placed {
        const {
            if analog_i2c::sdm::low::LOW.bit_range().1 != 0
                || analog_i2c::sdm::low::LOW.bit_range().0 + 1
                    != oer_chips_esp32s31_hal::layouts::PhyRfpllSdmCodeEncoded::LOW_WIDTH as u8
            {
                panic!("the layout's low SDM bits are the analog field's lanes");
            }
        };
        let [low, _, _, _] = self.bytes;
        analog_i2c::sdm::low::LOW.value_in(low)
    }
}

/// The crystal's frequency in megahertz, the SDM's divisor.
///
/// SOURCE: the HAL's `XTAL_HZ` (ESP-IDF 4d80c1b2
/// `soc/esp32s31/include/soc/clk_tree_defs.h:125-127`); rev0 ROM
/// `phy_rfpll_set_freq` divides by 0x28 for it, the selector byte
/// `phy_param[0x4f]` being 0 (oer-notes/research/622-step1-2026-12-07.md).
const CRYSTAL_MHZ: u64 = {
    use oer_chips_esp32s31_hal::system::boot::XTAL_HZ;
    if !XTAL_HZ.is_multiple_of(1_000_000) || XTAL_HZ / 1_000_000 != 0x28 {
        panic!("the ROM's SDM divisor for its selector 0 is the 40 MHz crystal");
    }
    (XTAL_HZ / 1_000_000) as u64
};

/// Stateless body of rev0 ROM `phy_rfpll_set_freq`, less its unread fifth byte.
///
/// The ROM divides by the crystal's frequency in megahertz, chosen by its
/// selector byte among 26, 32, 48 and 40 MHz; the S31 has one crystal, so
/// the divisor is that crystal's.
pub const fn calculate_rfpll_sdm(frequency_code: u16, offset: u8) -> RfpllSdmImage {
    let divisor = CRYSTAL_MHZ;

    let scaled_offset = ((offset as u32).wrapping_shl(18) as i32 / 1_000) as u32;
    let scaled_frequency = (frequency_code as u32).wrapping_shl(18);
    let scaled = scaled_offset.wrapping_add(scaled_frequency);
    let (shift, first_divisor) = if frequency_code > 4_000 {
        (5_u32, 27_u64)
    } else {
        (3_u32, 3_u64)
    };
    let encoded =
        ((((scaled as u64) << shift) / first_divisor / divisor) as u32).wrapping_add(0xff00_0000);

    let image = PhyRfpllSdmCodeEncoded::from_bits(encoded);
    RfpllSdmImage {
        bytes: [
            image.low(),
            image.lower_middle(),
            image.upper_middle(),
            image.most_significant(),
        ],
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfpllFrequencyRequest {
    pub frequency_code: u16,
    pub offset: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfpllFrequencyOutcome {
    pub lock_observed: bool,
    pub initial_cap: u16,
    pub final_cap: u16,
    pub accepted_cap_samples: u8,
}

#[cfg(test)]
pub(crate) mod journal_tests;
#[cfg(test)]
mod tests;
