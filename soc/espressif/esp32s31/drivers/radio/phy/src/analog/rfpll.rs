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

use crate::analog::i2c::analog_i2c;
use oer_soc_espressif_esp32s31_hal::layouts::PhyRfpllSdmCode;

mod procedure;
pub use procedure::TableFrequency;
#[cfg(test)]
pub(crate) use procedure::{
    FREQUENCY_READY_SAMPLES, SET_FREQUENCY_BOUND, SET_TABLE_FREQUENCY_BOUND, TRACK_CAP_BOUND,
};
pub(crate) use procedure::{
    read_calibrated_cap, set_frequency, set_table_frequency, table_frequency, track_cap,
};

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
/// SOURCE(esp32s31): rev0 ROM `phy_write_pll_cap` clamps a negative
/// sixteen-bit request to zero, writes the low byte, then writes `cap >> 8`
/// through `phy_i2c_writeReg_Mask(0x62, 0x02, 6, 6)`, which ORs the value
/// into the byte without masking it. The pinned archive's search
/// `phy_rfpll_cap_init_cal_new` does not bound its candidates and averages
/// them as sixteen-bit requests, downward ones wrapped below zero included,
/// so a candidate or an average can exceed `0x1ff`. The searches here take
/// the vendor's candidates and its sixteen-bit average; the code programmed
/// from one is masked to nine bits ([`Self::programmed`]).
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

    /// The code a search's sixteen-bit request programs: zero for a negative
    /// one, as ROM `phy_write_pll_cap` clamps it; otherwise its low nine
    /// bits.
    ///
    /// Above `0x1ff` the vendor also sets bit 7 of `RFPLL_CAPACITOR_HIGH`'s
    /// byte, `RFPLL_INITIAL_CONFIGURATION_HIGH` (its unmasked `cap >> 8`);
    /// this code does not, by the owner's decision of 2026-12-12. Why the
    /// vendor writes that bit is not known, and no stand run stands behind
    /// either: the initial codes of our boards lie mid-range, where no
    /// search reaches above `0x1ff`.
    pub const fn programmed(requested: u16) -> Self {
        if requested.cast_signed() < 0 {
            Self(0)
        } else {
            Self(requested & Self::MAX)
        }
    }

    /// The low byte, for `RFPLL_CAPACITOR_LOW`.
    pub const fn low_byte(self) -> u8 {
        oer_portable_values_bounded::bits::U8::<8>::field_u16::<0>(self.0).get()
    }

    /// Bit 8, for the one-bit `RFPLL_CAPACITOR_HIGH`.
    pub const fn high_bit(self) -> u8 {
        oer_portable_values_bounded::bits::U8::<8>::field_u16::<8>(self.0).get()
    }

    /// Bit 8 in `RFPLL_CAPACITOR_HIGH`: one of the one-bit field's two
    /// values.
    pub const fn high_field(self) -> oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Placed {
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
    pub const fn low(self) -> oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Placed {
        const {
            if analog_i2c::sdm::low::LOW.bit_range().1 != 0
                || analog_i2c::sdm::low::LOW.bit_range().0 as u32 + 1 != PhyRfpllSdmCode::LOW_WIDTH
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
/// SOURCE: the HAL's `XTAL` (ESP-IDF 4d80c1b2
/// `soc/esp32s31/include/soc/clk_tree_defs.h:125-127`); rev0 ROM
/// `phy_rfpll_set_freq` divides by 0x28 for it, the selector byte
/// `phy_param[0x4f]` being 0 (BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223).
const CRYSTAL_MHZ: u64 = {
    use oer_soc_espressif_esp32s31_hal::system::boot::XTAL;
    if !XTAL.get().is_multiple_of(1_000_000) || XTAL.get() / 1_000_000 != 0x28 {
        panic!("the ROM's SDM divisor for its selector 0 is the 40 MHz crystal");
    }
    (XTAL.get() / 1_000_000) as u64
};

/// A frequency the synthesizer's direct form is set to, in MHz: a code
/// of rev0 ROM `phy_rfpll_set_freq`, of the 2.4-GHz band or above 4 000.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SynthesizerFrequency {
    mhz: u16,
}

impl SynthesizerFrequency {
    /// The frequency of `mhz`: every code is the ROM's to divide.
    pub const fn from_mhz(mhz: u16) -> Self {
        Self { mhz }
    }

    /// The frequency in MHz.
    pub const fn mhz(self) -> u16 {
        self.mhz
    }

    /// The frequency `delta` MHz below.
    pub const fn below(self, delta: u16) -> Self {
        Self {
            mhz: self.mhz.wrapping_sub(delta),
        }
    }
}

/// Stateless body of rev0 ROM `phy_rfpll_set_freq`, less its unread fifth
/// byte and its offset.
///
/// SOURCE: libphy `phy_chip_set_chan_offset`, `phy_chip_set_chan`: the
/// vendor's offset is the board crystal's correction from the initialization data (`phy_param+0x9f`, `+0xa0`),
/// stored by `phy_chip_set_chan_offset` as the signed word `phy_param+0x20`
/// that `phy_chip_set_chan` passes the synthesizer at each channel; ours
/// has no such correction, so the offset is zero and not a parameter.
///
/// The ROM divides by the crystal's frequency in megahertz, chosen by its
/// selector byte among 26, 32, 48 and 40 MHz; the S31 has one crystal, so
/// the divisor is that crystal's.
pub const fn calculate_rfpll_sdm(frequency: SynthesizerFrequency) -> RfpllSdmImage {
    let frequency_code = frequency.mhz();
    let scaled = (frequency_code as u32).wrapping_shl(18);
    // The ROM's 64-bit shift and divisions: a 32-bit value shifted by five
    // at most cannot wrap, and every divisor is a nonzero constant.
    let shifted = if frequency_code > 4_000 {
        (scaled as u64).wrapping_shl(5) / 27
    } else {
        (scaled as u64).wrapping_shl(3) / 3
    };
    // The ROM's 32-bit register keeps the quotient's low word.
    let encoded =
        oer_portable_values_bounded::bits::U32::<32>::field_u64::<0>(shifted / CRYSTAL_MHZ)
            .get()
            .wrapping_add(0xff00_0000);

    let parts = PhyRfpllSdmCode::split(encoded);
    RfpllSdmImage {
        bytes: [
            parts.low.get(),
            parts.lower_middle.get(),
            parts.upper_middle.get(),
            parts.most_significant.get(),
        ],
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfpllFrequencyRequest {
    pub frequency: SynthesizerFrequency,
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
