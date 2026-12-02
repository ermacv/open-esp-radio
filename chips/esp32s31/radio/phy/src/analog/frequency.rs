//! Rust-owned ESP32-S31 cold frequency-table generation.
//!
//! The pinned reference is `libphy.a[phy_hw_freq.o]::phy_get_rf_freq_init`,
//! size `0x1d8`, and the rev0 ROM leaves `phy_get_data_sat`,
//! `phy_get_freq_mem_param`, `phy_freq_i2c_mem_write`, and
//! `phy_wr_rf_freq_mem`. The vendor parent materializes one three-word record
//! at a time for 85 frequencies beginning at `0x960`.
//!
//! Rust retains only the interpolation scalars and the current entry/word
//! indices. It never allocates or stores the complete 1,020-byte table in
//! SRAM. Every hardware-memory publication is an identity-bound finite MMIO
//! action completed by the caller.

use crate::analog::{
    i2c::{Address, analog_i2c},
    rfpll::{RfpllFrequencyOutcome, calculate_rfpll_sdm},
};
use oer_chips_esp32s31_hal::types::FrequencyRegisterMode;

use oer_chips_esp32s31_hal::{
    layouts::{
        PhyFrequencyI2cCommandCommand, PhyFrequencyMemoryRecordCapAndSdm,
        PhyFrequencyMemoryRecordSdmHigh, PhyFrequencyMemoryRecordXtalDuty,
    },
    radio::phy::frequency::{
        FrequencyMemoryAddress, FrequencyMemoryPayload, PhyFrequencyI2cNumberAddresses,
    },
};

mod procedure;
#[cfg(test)]
pub(crate) use procedure::{CHANNEL_FREQUENCY_INIT_BOUND, FREQUENCY_I2C_BOUND, frequency_table};
pub(crate) use procedure::{cap_memory, channel_frequency_init, frequency_i2c};

pub const PHY_FREQUENCY_TABLE_ENTRY_COUNT: u8 = 85;
pub const PHY_FREQUENCY_TABLE_FIRST_CODE: u16 = 0x960;
// `phy_get_freq_mem_param(2)` packs three distinct values: the low byte is
// the kind-2 I2C-memory base (0x12), the middle byte is the stride (7), and
// the high byte is the RF-record base (0x20 = 0x12 + 2 * 7).
const PHY_FREQUENCY_I2C_MEMORY_BASE: u8 = 0x12;
const PHY_RF_FREQUENCY_MEMORY_BASE: u8 = 0x20;
const PHY_FREQUENCY_MEMORY_ENTRY_STRIDE: u16 = 7;
const PHY_FREQUENCY_MEMORY_WORD_STRIDE: u16 = 3;
const PHY_FREQUENCY_MEMORY_MODE: u8 = 7;

/// One entry of the frequency table, below the table's count by construction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct TableEntry(u8);

impl TableEntry {
    const FIRST: Self = Self(0);

    const fn next(self) -> Option<Self> {
        if self.0 < PHY_FREQUENCY_TABLE_ENTRY_COUNT - 1 {
            Some(Self(self.0 + 1))
        } else {
            None
        }
    }

    const fn index(self) -> u8 {
        self.0
    }
}

/// One word of a frequency-memory record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecordWord {
    CapAndSdm,
    SdmHigh,
    XtalDuty,
}

impl RecordWord {
    const fn next(self) -> Option<Self> {
        match self {
            Self::CapAndSdm => Some(Self::SdmHigh),
            Self::SdmHigh => Some(Self::XtalDuty),
            Self::XtalDuty => None,
        }
    }
}

const CAP_INTERPOLATION_DIVISOR: i32 = 64;

/// The address of `word` of `entry`'s record.
const fn record_address(entry: TableEntry, word: RecordWord) -> FrequencyMemoryAddress {
    const STRIDE: u16 = PHY_FREQUENCY_MEMORY_ENTRY_STRIDE;
    const WORD: u16 = PHY_FREQUENCY_MEMORY_WORD_STRIDE;
    const BASE: u8 = PHY_RF_FREQUENCY_MEMORY_BASE;
    match word {
        RecordWord::CapAndSdm => {
            FrequencyMemoryAddress::scaled::<{ STRIDE as u32 }, { BASE as u32 }>(entry.index())
        }
        RecordWord::SdmHigh => FrequencyMemoryAddress::scaled::<
            { STRIDE as u32 },
            { BASE as u32 + WORD as u32 },
        >(entry.index()),
        RecordWord::XtalDuty => FrequencyMemoryAddress::scaled::<
            { STRIDE as u32 },
            { BASE as u32 + 2 * WORD as u32 },
        >(entry.index()),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyTableParameters {
    /// Explicit replacement for `phy_param[0x4f]`.
    pub crystal_selector: u8,
    /// Explicit replacement for `phy_param[0x19f]`.
    pub middle_xtal_duty: u8,
    /// Explicit replacement for `phy_param[0x1a0]`.
    pub outer_xtal_duty: u8,
    /// Upper five bits read once from PHY-I2C block `0x63`, register `6`.
    pub sdm_register_six_upper: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyMemoryRecord {
    cap_and_sdm: PhyFrequencyMemoryRecordCapAndSdm,
    sdm_high: PhyFrequencyMemoryRecordSdmHigh,
    xtal_duty: PhyFrequencyMemoryRecordXtalDuty,
}

impl PhyFrequencyMemoryRecord {
    /// The record's three words in their order, as the memory's payloads.
    #[cfg(test)]
    pub const fn payloads(self) -> [FrequencyMemoryPayload; 3] {
        [
            self.word(RecordWord::CapAndSdm),
            self.word(RecordWord::SdmHigh),
            self.word(RecordWord::XtalDuty),
        ]
    }

    const fn word(self, word: RecordWord) -> FrequencyMemoryPayload {
        match word {
            RecordWord::CapAndSdm => FrequencyMemoryPayload::CapAndSdm(self.cap_and_sdm),
            RecordWord::SdmHigh => FrequencyMemoryPayload::SdmHigh(self.sdm_high),
            RecordWord::XtalDuty => FrequencyMemoryPayload::XtalDuty(self.xtal_duty),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyTableRequest {
    pub parameters: PhyFrequencyTableParameters,
    pub low_frequency_cap: u16,
    pub high_frequency_cap: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyTableOutcome {
    pub entries_written: u8,
    pub low_frequency_cap: u16,
    pub high_frequency_cap: u16,
}

/// Exact stateless body of pinned `libphy.a[phy_rx_cal.o]::phy_get_xtal_duty`.
pub const fn phy_frequency_xtal_duty(
    frequency_code: u16,
    middle_xtal_duty: u8,
    outer_xtal_duty: u8,
) -> u8 {
    if frequency_code.wrapping_sub(0x975) <= 38 {
        middle_xtal_duty
    } else {
        outer_xtal_duty
    }
}

const fn interpolated_cap(low: u16, high: u16, index: u8) -> u16 {
    let low = low as i16 as i32;
    let delta = (high as i16 as i32).wrapping_sub(low);
    let interpolated =
        low.wrapping_add(delta.wrapping_mul(index as i32) / CAP_INTERPOLATION_DIVISOR);
    if interpolated < 0 {
        0
    } else if interpolated > 0x1ff {
        0x1ff
    } else {
        interpolated as u16
    }
}

/// Reproduce one packed three-word `phy_wr_rf_freq_mem` input record.
pub const fn phy_frequency_memory_record(
    request: PhyFrequencyTableRequest,
    index: u8,
) -> PhyFrequencyMemoryRecord {
    let frequency_code = PHY_FREQUENCY_TABLE_FIRST_CODE.wrapping_add(index as u16);
    let image = calculate_rfpll_sdm(frequency_code, request.parameters.crystal_selector, 0);
    let sdm = image.bytes();
    let cap = interpolated_cap(request.low_frequency_cap, request.high_frequency_cap, index);
    const CAP_CONFIGURATION: u8 = placed!(
        analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
        1
    )
    .apply(
        placed!(
            analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_LOW,
            0x3f
        )
        .apply(0),
    );
    // The code's high bit is one bit: either image of the one-bit field.
    let cap_high = if cap.to_le_bytes()[1] == 0 {
        placed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 0).apply(CAP_CONFIGURATION)
    } else {
        placed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 1).apply(CAP_CONFIGURATION)
    };
    let sdm_low = image.low().apply(request.parameters.sdm_register_six_upper);
    let xtal_duty = phy_frequency_xtal_duty(
        frequency_code,
        request.parameters.middle_xtal_duty,
        request.parameters.outer_xtal_duty,
    );

    PhyFrequencyMemoryRecord {
        cap_and_sdm: PhyFrequencyMemoryRecordCapAndSdm::ZERO
            .with_cap_low(cap.to_le_bytes()[0])
            .with_cap_high_byte(cap_high)
            .with_sdm_low_byte(sdm_low),
        sdm_high: PhyFrequencyMemoryRecordSdmHigh::ZERO
            .with_lower_middle(sdm[1])
            .with_upper_middle(sdm[2])
            .with_most_significant(sdm[3]),
        xtal_duty: PhyFrequencyMemoryRecordXtalDuty::ZERO.with_value(xtal_duty),
    }
}

/// A payload's word as a number, for tests that compare it with the
/// vendor's packed images.
#[cfg(test)]
pub(crate) const fn payload_bits(payload: FrequencyMemoryPayload) -> u32 {
    match payload {
        FrequencyMemoryPayload::CapAndSdm(word) => word.bits(),
        FrequencyMemoryPayload::SdmHigh(word) => word.bits(),
        FrequencyMemoryPayload::XtalDuty(word) => word.bits(),
        FrequencyMemoryPayload::I2cCommand(word) => word.bits(),
    }
}

/// A word read from frequency memory, for tests.
#[cfg(test)]
pub(crate) const fn read_word(bits: u32) -> PhyFrequencyMemoryRecordCapAndSdm {
    PhyFrequencyMemoryRecordCapAndSdm::from_bits(bits)
}

/// Exact non-I/O arithmetic of complete rev0 ROM
/// `phy_get_freq_mem_addr`: `base + index * stride + offset`, retained to the
/// sixteen-bit frequency-memory address domain.
#[cfg(test)]
pub const fn phy_get_freq_mem_addr(base: u32, stride: u32, index: u32, offset: u32) -> u16 {
    base.wrapping_add(index.wrapping_mul(stride))
        .wrapping_add(offset) as u16
}

const PHY_RF_FREQUENCY_MEMORY_WRITE_MODE: u8 = 3;

/// Signed capacitor correction accepted by `phy_pll_cap_mem_update`.
///
/// The ROM status-based correction chooses ±2. The current archive's RFPLL
/// search supplies a measured signed delta instead; the memory operation is
/// shared by both callers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyCapCorrection(i16);

impl PhyFrequencyCapCorrection {
    pub const fn from_delta(delta: i16) -> Self {
        Self(delta)
    }

    pub const fn delta(self) -> i16 {
        self.0
    }
}

/// Inputs that `phy_pll_cap_mem_update` reads from shared globals.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyCapMemoryRequest {
    pub correction: PhyFrequencyCapCorrection,
    pub current_channel: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyCapMemoryOutcome {
    /// Entries whose corrected capacitor code was written.
    pub entries_updated: u8,
    /// Entries whose corrected code left 0 to 511 and were not written: their
    /// tuning is the one they had, lost to this correction.
    pub entries_out_of_range: u8,
    pub correction: PhyFrequencyCapCorrection,
    pub restored_frequency_index: u8,
}

/// One RF frequency-memory word corrected as rev0 ROM
/// `phy_pll_cap_mem_update` corrects it, built only from a capacitor code of
/// 0 to 511: the word with the corrected code's low byte and its bit 8 in
/// place and bits 15 and 13:8 of the read word kept; `None` when the
/// corrected code leaves the range, and the entry is then not written.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_PACKING (the word's lanes). The ROM writes
/// a code outside nine bits unguarded, its sign spilling above the payload
/// into the write mode; this word is never built from one.
pub fn phy_frequency_cap_adjusted_word(
    read: PhyFrequencyMemoryRecordCapAndSdm,
    correction: PhyFrequencyCapCorrection,
) -> Option<PhyFrequencyMemoryRecordCapAndSdm> {
    let cap = u16::from_le_bytes([
        read.cap_low(),
        analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH.extract(read.cap_high_byte()),
    ]);
    let adjusted = i32::from(cap) + i32::from(correction.delta());
    let code = crate::analog::rfpll::RfpllCapacitorCode::new(u16::try_from(adjusted).ok()?)?;
    // The ROM keeps bits 15 and 13:8 of the read word, the capacitor's high
    // byte without its bit 8, and clears the SDM byte.
    Some(
        PhyFrequencyMemoryRecordCapAndSdm::ZERO
            .with_cap_low(code.low_byte())
            .with_cap_high_byte(code.high_field().apply(read.cap_high_byte())),
    )
}

/// Exact low-byte channel image restored by `phy_pll_cap_mem_update`.
pub const fn phy_frequency_channel_index(channel: u16) -> u8 {
    crate::channel::channel_to_frequency(channel).wrapping_sub(0x60) as u8
}

/// Publication policy selected by the final argument of complete rev0 ROM
/// `phy_freq_i2c_write_set`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyI2cPublication {
    /// Cold initialization republishes command memory and its number-address
    /// table (`phy_freq_i2c_data_write(1)`).
    MemoryAndAddresses,
    /// Retained wake preserves command memory and republishes only the
    /// number-address table (`phy_freq_i2c_data_write(0)`).
    AddressesOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyI2cRequest {
    /// Explicit replacement for the single bit read from `phy_param[0x1af]`.
    pub front_end_parameter_bit: bool,
    pub publication: PhyFrequencyI2cPublication,
}

impl PhyFrequencyI2cRequest {
    pub const fn cold(front_end_parameter_bit: bool) -> Self {
        Self {
            front_end_parameter_bit,
            publication: PhyFrequencyI2cPublication::MemoryAndAddresses,
        }
    }

    pub const fn retained_wake(front_end_parameter_bit: bool) -> Self {
        Self {
            front_end_parameter_bit,
            publication: PhyFrequencyI2cPublication::AddressesOnly,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyI2cOutcome {
    pub rfpll_register_0b: u8,
    pub sdm_register_0: u8,
    pub front_end_register_3: u8,
    pub number_addresses: PhyFrequencyI2cNumberAddresses,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PhyFrequencyI2cDescriptor {
    address: Address,
    encoded_index: u8,
    data: [u8; 3],
}

impl PhyFrequencyI2cDescriptor {
    const fn kind(self) -> u8 {
        self.encoded_index >> 4
    }

    const fn index(self) -> u8 {
        self.encoded_index & 0x0f
    }

    const fn number_address(self) -> u8 {
        match self.kind() {
            0 => self.index(),
            1 => self.index().wrapping_add(1),
            _ => self.index().wrapping_add(4),
        }
    }

    const fn memory_write_count(self) -> u8 {
        if self.kind() == 0 { 3 } else { 1 }
    }

    const fn memory_write(
        self,
        copy_index: u8,
    ) -> (FrequencyMemoryAddress, FrequencyMemoryPayload, u8) {
        // `phy_freq_i2c_write_set` stores the register byte before the block
        // byte in frequency command memory: `[block, register, data]` as the
        // little-endian word `data << 16 | register << 8 | block`.
        let register_block = PhyFrequencyI2cCommandCommand::ZERO
            .with_register(self.address.index())
            .with_block(self.address.block());
        let [first, second, third] = self.data;
        let data_word = register_block.with_data(match copy_index {
            0 => first,
            1 => second,
            _ => third,
        });
        let index = self.index();
        let (address, word, mode) = match self.kind() {
            0 => (
                match copy_index {
                    0 => FrequencyMemoryAddress::scaled::<3, 0>(index),
                    1 => FrequencyMemoryAddress::scaled::<3, 3>(index),
                    _ => FrequencyMemoryAddress::scaled::<3, 6>(index),
                },
                data_word,
                PHY_FREQUENCY_MEMORY_MODE,
            ),
            1 => (
                FrequencyMemoryAddress::scaled::<3, 9>(index),
                register_block.with_data(first),
                PHY_FREQUENCY_MEMORY_MODE,
            ),
            _ => (
                FrequencyMemoryAddress::scaled::<2, { PHY_FREQUENCY_I2C_MEMORY_BASE as u32 }>(
                    index,
                ),
                register_block,
                3,
            ),
        };
        (address, FrequencyMemoryPayload::I2cCommand(word), mode)
    }
}

const fn frequency_i2c_descriptor(
    index: u8,
    rfpll_register_0b: u8,
    sdm_register_0: u8,
    front_end_register_3: u8,
    front_end_parameter_bit: bool,
) -> PhyFrequencyI2cDescriptor {
    match index {
        0 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::rfpll::capacitor_low::ADDRESS,
            encoded_index: 0x20,
            data: [0; 3],
        },
        1 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::rfpll::capacitor_high::ADDRESS,
            encoded_index: 0x21,
            data: [0; 3],
        },
        2 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::sdm::update_enable::ADDRESS,
            encoded_index: 0x10,
            data: [
                placed!(analog_i2c::sdm::update_enable::UPDATE_ENABLE, 0).apply(sdm_register_0),
                0,
                0,
            ],
        },
        3 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::sdm::low::ADDRESS,
            encoded_index: 0x22,
            data: [0; 3],
        },
        4 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::sdm::lower_middle_byte::ADDRESS,
            encoded_index: 0x23,
            data: [0; 3],
        },
        5 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::sdm::upper_middle_byte::ADDRESS,
            encoded_index: 0x24,
            data: [0; 3],
        },
        6 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::sdm::most_significant_byte::ADDRESS,
            encoded_index: 0x25,
            data: [0; 3],
        },
        7 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::sdm::update_enable::ADDRESS,
            encoded_index: 0x11,
            data: [
                placed!(analog_i2c::sdm::update_enable::UPDATE_ENABLE, 1).apply(sdm_register_0),
                0,
                0,
            ],
        },
        8 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::rfpll::capacitor_search_enable::ADDRESS,
            encoded_index: 0x12,
            data: [rfpll_register_0b, 0, 0],
        },
        9 => PhyFrequencyI2cDescriptor {
            address: analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS,
            encoded_index: 0x26,
            data: [0; 3],
        },
        _ => {
            let selected = if front_end_parameter_bit {
                placed!(
                    analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE,
                    1
                )
                .apply(front_end_register_3)
            } else {
                front_end_register_3
            };
            PhyFrequencyI2cDescriptor {
                address: analog_i2c::bbtop::shared_rx_gain_calibration_enable::ADDRESS,
                encoded_index: 0,
                data: [
                    selected,
                    placed!(
                        analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE,
                        0
                    )
                    .apply(front_end_register_3),
                    selected,
                ],
            }
        }
    }
}

const fn phy_frequency_i2c_number_addresses(
    rfpll_register_0b: u8,
    sdm_register_0: u8,
    front_end_register_3: u8,
    front_end_parameter_bit: bool,
) -> PhyFrequencyI2cNumberAddresses {
    let mut values = [0_u8; 11];
    let mut index = 0;
    while index != values.len() {
        values[index] = frequency_i2c_descriptor(
            index as u8,
            rfpll_register_0b,
            sdm_register_0,
            front_end_register_3,
            front_end_parameter_bit,
        )
        .number_address();
        index += 1;
    }
    match PhyFrequencyI2cNumberAddresses::new(values) {
        Some(addresses) => addresses,
        None => panic!("recovered PHY-I2C number address exceeds its PAC domain"),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyChannelFrequencyInitControl {
    /// Explicit replacement for the hidden `phy_param[0x193]` branch.
    pub frequency_register_mode: FrequencyRegisterMode,
    /// Rust-owned replacement for `phy_param[0xa4] & 0x20`.
    pub frequency_table_initialized: bool,
    /// Explicit replacement for the bit read from `phy_param[0x1af]`.
    pub front_end_parameter_bit: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyChannelFrequencyInitRequest {
    /// Explicit replacement for the hidden `phy_param[0x193]` branch.
    pub frequency_register_mode: FrequencyRegisterMode,
    /// Rust-owned replacement for `phy_param[0xa4] & 0x20`.
    pub frequency_table_initialized: bool,
    /// Explicit replacement for `phy_param[0x4f]`.
    pub crystal_selector: u8,
    /// Explicit replacement for `phy_param[0x19f]`.
    pub middle_xtal_duty: u8,
    /// Explicit replacement for `phy_param[0x1a0]`.
    pub outer_xtal_duty: u8,
    /// Explicit replacement for the bit read from `phy_param[0x1af]`.
    pub front_end_parameter_bit: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyChannelFrequencyCalibrationOutcome {
    pub nominal: RfpllFrequencyOutcome,
    pub low: RfpllFrequencyOutcome,
    pub high: RfpllFrequencyOutcome,
    pub table: PhyFrequencyTableOutcome,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyChannelFrequencyInitOutcome {
    pub table_was_initialized: bool,
    pub table_is_initialized: bool,
    pub calibration: Option<PhyChannelFrequencyCalibrationOutcome>,
    pub i2c: PhyFrequencyI2cOutcome,
}

#[cfg(test)]
mod journal_tests;
#[cfg(test)]
mod tests;
