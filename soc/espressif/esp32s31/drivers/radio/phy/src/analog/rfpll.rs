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
use oer_soc_espressif_esp32s31_root::layouts::PhyRfpllSdmCode;

mod procedure;
#[cfg(test)]
pub(crate) use procedure::{FREQUENCY_READY, LOCK_POLL};
pub use procedure::{TableFrequency, await_frequency, switch_synthesizer};
pub(crate) use procedure::{
    read_calibrated_cap, set_frequency, set_table_frequency, table_frequency, track_cap,
};

/// Capacitor-status samples one search direction permits.
pub const CAP_SEARCH_SAMPLES_PER_DIRECTION: u8 = 30;
/// Direction-specific boundary statuses which end one search direction early.
const CAP_SEARCH_BOUNDARIES: u8 = 2;

/// The calibrated capacitor as the RFPLL holds it: ten bits.
///
/// SOURCE(esp32s31): rev0 ROM `phy_read_pll_cap`: block `0x62` register 5, then register 7's
/// bits 1:0 as the ninth and tenth bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapacitorReading(u16);

impl CapacitorReading {
    /// The byte and the two bits as read.
    pub(crate) const fn read(low: u8, high: u8) -> Self {
        Self(u16::from_le_bytes([low, high]))
    }

    /// The reading.
    pub const fn get(self) -> u16 {
        self.0
    }

    /// The request that asks for this reading's code.
    pub(crate) const fn request(self) -> CapacitorRequest {
        CapacitorRequest(self.0)
    }

    /// The reading `value`, for a test.
    #[cfg(test)]
    pub(crate) const fn of(value: u16) -> Self {
        Self(value)
    }
}

/// A capacitor a search asks for: the vendor's sixteen bits, wrapped below zero and not bounded
/// above. What is programmed of it is [`RfpllCapacitorCode::programmed`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapacitorRequest(u16);

impl CapacitorRequest {
    /// The request's sixteen bits.
    pub const fn get(self) -> u16 {
        self.0
    }

    /// The request `value`: a search's candidate or its average.
    pub(crate) const fn of(value: u16) -> Self {
        Self(value)
    }
}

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
    pub const fn programmed(request: CapacitorRequest) -> Self {
        let requested = request.0;
        if requested.cast_signed() < 0 {
            Self(0)
        } else {
            Self(requested & Self::MAX)
        }
    }

    /// `value` held to the codes there are.
    pub(crate) const fn clamped(value: i32) -> Self {
        Self(if value < 0 {
            0
        } else if value > Self::MAX as i32 {
            Self::MAX
        } else {
            // Within the nine bits: its low halfword is all of it.
            crate::calibration::math::low_u16(value)
        })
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
    pub const fn high_field(self) -> oer_soc_espressif_esp32s31_root::analog_i2c::Placed {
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
    pub const fn low(self) -> oer_soc_espressif_esp32s31_root::analog_i2c::Placed {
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
/// SOURCE: the register model's `XTAL`; rev0 ROM
/// `phy_rfpll_set_freq` divides by 0x28 for it, the selector byte
/// `phy_param[0x4f]` being 0 (BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223).
const CRYSTAL_MHZ: u64 = {
    use oer_soc_espressif_esp32s31_root::clock_sources::XTAL;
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

    /// rev0 ROM `phy_chan_to_freq` over its argument word, in which a channel
    /// number (up to 14) and a frequency in MHz (above 14) share one number:
    /// the frequency the word names. [`TableFrequency::new`] reads its constant
    /// as this word.
    pub(crate) const fn of_rom_code(code: u16) -> Self {
        Self::from_mhz(if code > 14 {
            code
        } else if code == 14 {
            2_484
        } else {
            2_407_u16.wrapping_add(code.wrapping_mul(5))
        })
    }

    /// The frequency a channel's step, 5 MHz, below.
    pub const fn channel_step_below(self) -> Self {
        Self {
            mhz: self.mhz.wrapping_sub(5),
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
    pub lock: crate::wait::Seen,
    pub initial_cap: CapacitorReading,
    pub final_cap: CapacitorRequest,
    pub accepted_cap_samples: u8,
}

#[cfg(test)]
pub(crate) mod journal_tests;
#[cfg(test)]
mod tests;
