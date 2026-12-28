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

use crate::analog::crystal_duty::CrystalDuty;
use crate::analog::rfpll::CapacitorReading;
use crate::analog::{
    i2c::{Address, analog_i2c},
    rfpll::{RfpllFrequencyOutcome, calculate_rfpll_sdm},
};
use oer_portable_values_bounded::Index;

use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_hal::{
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
pub(crate) use procedure::frequency_table;
pub(crate) use procedure::{cap_memory, channel_frequency_init, frequency_i2c};

pub const PHY_FREQUENCY_TABLE_ENTRY_COUNT: u8 = 85;
// `phy_get_freq_mem_param(2)` packs three distinct values: the low byte is
// the kind-2 I2C-memory base (0x12), the middle byte is the stride (7), and
// the high byte is the RF-record base (0x20 = 0x12 + 2 * 7). The vendor
// reads FE +0x028 (or +0x024 for kind 0) before each of its 95
// frequency-memory writes and takes these fields from the word it wrote
// itself (`phy_freq_reg_init`); ours takes them from these constants and
// does not read the word back ("a register the code wrote is not read
// again"). The 95 writes are the vendor's values.
const PHY_FREQUENCY_I2C_MEMORY_BASE: u8 = 0x12;
const PHY_RF_FREQUENCY_MEMORY_BASE: u8 = 0x20;
const PHY_FREQUENCY_MEMORY_ENTRY_STRIDE: u16 = 7;
const PHY_FREQUENCY_MEMORY_WORD_STRIDE: u16 = 3;
const PHY_FREQUENCY_MEMORY_MODE: u8 = 7;

/// One entry of the frequency table.
type TableEntry = oer_portable_values_bounded::Index<{ PHY_FREQUENCY_TABLE_ENTRY_COUNT as usize }>;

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

/// The frequency of `entry`: 2 400 MHz and one more an entry.
const fn entry_frequency(entry: TableEntry) -> crate::analog::rfpll::SynthesizerFrequency {
    crate::analog::rfpll::SynthesizerFrequency::from_mhz(2_400_u16.wrapping_add(entry.to_u16()))
}

const CAP_INTERPOLATION_DIVISOR: i32 = 64;

/// The address of `word` of `entry`'s record.
const fn record_address(entry: TableEntry, word: RecordWord) -> FrequencyMemoryAddress {
    const STRIDE: u16 = PHY_FREQUENCY_MEMORY_ENTRY_STRIDE;
    const WORD: u16 = PHY_FREQUENCY_MEMORY_WORD_STRIDE;
    const BASE: u8 = PHY_RF_FREQUENCY_MEMORY_BASE;
    match word {
        RecordWord::CapAndSdm => {
            FrequencyMemoryAddress::scaled::<{ STRIDE as u32 }, { BASE as u32 }>(entry.to_u8())
        }
        RecordWord::SdmHigh => FrequencyMemoryAddress::scaled::<
            { STRIDE as u32 },
            { BASE as u32 + WORD as u32 },
        >(entry.to_u8()),
        RecordWord::XtalDuty => FrequencyMemoryAddress::scaled::<
            { STRIDE as u32 },
            { BASE as u32 + 2 * WORD as u32 },
        >(entry.to_u8()),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyTableParameters {
    /// Explicit replacement for `phy_param[0x19f]`.
    pub middle_xtal_duty: CrystalDuty,
    /// Explicit replacement for `phy_param[0x1a0]`.
    pub outer_xtal_duty: CrystalDuty,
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
    pub low_frequency_cap: CapacitorReading,
    pub high_frequency_cap: CapacitorReading,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyTableOutcome {
    pub entries_written: u8,
    pub low_frequency_cap: CapacitorReading,
    pub high_frequency_cap: CapacitorReading,
}

/// Exact stateless body of pinned `libphy.a[phy_rx_cal.o]::phy_get_xtal_duty`.
pub const fn phy_frequency_xtal_duty(
    frequency: crate::analog::rfpll::SynthesizerFrequency,
    middle_xtal_duty: CrystalDuty,
    outer_xtal_duty: CrystalDuty,
) -> CrystalDuty {
    if frequency.mhz().wrapping_sub(0x975) <= 38 {
        middle_xtal_duty
    } else {
        outer_xtal_duty
    }
}

const fn interpolated_cap(low: CapacitorReading, high: CapacitorReading, entry: TableEntry) -> u16 {
    let low = low.get().cast_signed() as i32;
    let delta = (high.get().cast_signed() as i32).wrapping_sub(low);
    let interpolated =
        low.wrapping_add(delta.wrapping_mul(entry.to_u8() as i32) / CAP_INTERPOLATION_DIVISOR);
    if interpolated < 0 {
        0
    } else if interpolated > 0x1ff {
        0x1ff
    } else {
        // Within 0 to 0x1ff: its low halfword is all of it.
        crate::calibration::math::low_u16(interpolated)
    }
}

/// Reproduce one packed three-word `phy_wr_rf_freq_mem` input record.
pub(crate) const fn phy_frequency_memory_record(
    request: PhyFrequencyTableRequest,
    entry: TableEntry,
) -> PhyFrequencyMemoryRecord {
    let frequency = entry_frequency(entry);
    let image = calculate_rfpll_sdm(frequency);
    let sdm = image.bytes();
    let cap = interpolated_cap(request.low_frequency_cap, request.high_frequency_cap, entry);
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
    let cap_high = if oer_portable_values_bounded::bits::U8::<8>::field_u16::<8>(cap).get() == 0 {
        placed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 0).apply(CAP_CONFIGURATION)
    } else {
        placed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 1).apply(CAP_CONFIGURATION)
    };
    let sdm_low = image.low().apply(request.parameters.sdm_register_six_upper);
    let xtal_duty = phy_frequency_xtal_duty(
        frequency,
        request.parameters.middle_xtal_duty,
        request.parameters.outer_xtal_duty,
    );

    PhyFrequencyMemoryRecord {
        cap_and_sdm: PhyFrequencyMemoryRecordCapAndSdm::ZERO
            .with_cap_low(oer_portable_values_bounded::bits::U8::<8>::field_u16::<0>(cap).get())
            .with_cap_high_byte(cap_high)
            .with_sdm_low_byte(sdm_low),
        sdm_high: PhyFrequencyMemoryRecordSdmHigh::ZERO
            .with_lower_middle(sdm[1])
            .with_upper_middle(sdm[2])
            .with_most_significant(sdm[3]),
        xtal_duty: PhyFrequencyMemoryRecordXtalDuty::ZERO.with_value(xtal_duty.get()),
    }
}

/// A payload's word as a number, for tests that compare it with the
/// vendor's packed images.
#[cfg(test)]
pub(crate) fn payload_bits(payload: FrequencyMemoryPayload) -> u32 {
    use oer_portable_machine_mmio::LayoutWord;
    match payload {
        FrequencyMemoryPayload::CapAndSdm(word) => word.word(),
        FrequencyMemoryPayload::SdmHigh(word) => word.word(),
        FrequencyMemoryPayload::XtalDuty(word) => word.word(),
        FrequencyMemoryPayload::I2cCommand(word) => word.word(),
    }
}

/// A word read from frequency memory, for tests: its three bytes, low
/// first, into the record's fields; the memory's word has no fourth.
#[cfg(test)]
pub(crate) fn read_word(bits: u32) -> PhyFrequencyMemoryRecordCapAndSdm {
    let [cap_low, cap_high, sdm_low, rest] = bits.to_le_bytes();
    assert_eq!(rest, 0, "a frequency memory word is 24 bits");
    PhyFrequencyMemoryRecordCapAndSdm::ZERO
        .with_cap_low(cap_low)
        .with_cap_high_byte(cap_high)
        .with_sdm_low_byte(sdm_low)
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
    /// The tuned channel's frequency, which the memory is restored to.
    pub current: crate::analog::rfpll::TableFrequency,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyCapMemoryOutcome {
    /// Entries whose corrected capacitor code was written.
    pub entries_updated: u8,
    /// Entries whose corrected code left 0 to 511 and were not written: their
    /// tuning is the one they had, lost to this correction.
    pub entries_out_of_range: u8,
    pub correction: PhyFrequencyCapCorrection,
    pub restored_frequency_index: oer_portable_values_bounded::Index<256>,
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
    // A sixteen-bit code and a sixteen-bit delta: the sum cannot wrap in
    // `i32`.
    let adjusted = i32::from(cap).wrapping_add(i32::from(correction.delta()));
    let code = crate::analog::rfpll::RfpllCapacitorCode::new(u16::try_from(adjusted).ok()?)?;
    // The ROM keeps bits 15 and 13:8 of the read word, the capacitor's high
    // byte without its bit 8, and clears the SDM byte.
    Some(
        PhyFrequencyMemoryRecordCapAndSdm::ZERO
            .with_cap_low(code.low_byte())
            .with_cap_high_byte(code.high_field().apply(read.cap_high_byte())),
    )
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
    pub publication: PhyFrequencyI2cPublication,
}

impl PhyFrequencyI2cRequest {
    pub const fn cold() -> Self {
        Self {
            publication: PhyFrequencyI2cPublication::MemoryAndAddresses,
        }
    }

    pub const fn retained_wake() -> Self {
        Self {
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

/// Where a descriptor's words lie in the frequency command memory, and what they carry.
///
/// SOURCE(esp32s31): rev0 ROM `phy_freq_i2c_write_set` and `phy_freq_i2c_num_addr` tell the three
/// apart by the high half of the descriptor's byte: 0, 1 and 2, the low half its place among them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Command {
    /// Three words of one register, each with its own data byte.
    Triple([u8; 3]),
    /// One word with its data byte, the `place`th of three.
    Single { place: Index<3>, data: u8 },
    /// One word without data, the `place`th of seven: the byte is the frequency record's.
    Recorded(Index<7>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PhyFrequencyI2cDescriptor {
    address: Address,
    command: Command,
}

impl PhyFrequencyI2cDescriptor {
    /// Its number address.
    const fn number_address(self) -> u8 {
        match self.command {
            Command::Triple(_) => 0,
            Command::Single { place, .. } => place.to_u8().wrapping_add(1),
            Command::Recorded(place) => place.to_u8().wrapping_add(4),
        }
    }

    /// Its words given to `write` in their order: the address, the word, the write mode.
    fn each(self, mut write: impl FnMut(FrequencyMemoryAddress, FrequencyMemoryPayload, u8)) {
        // `phy_freq_i2c_write_set` stores the register byte before the block
        // byte in frequency command memory: `[block, register, data]` as the
        // little-endian word `data << 16 | register << 8 | block`.
        let word = PhyFrequencyI2cCommandCommand::ZERO
            .with_register(self.address.index())
            .with_block(self.address.block());
        let with = |data| FrequencyMemoryPayload::I2cCommand(word.with_data(data));
        match self.command {
            Command::Triple([first, second, third]) => {
                for (address, data) in [
                    (FrequencyMemoryAddress::scaled::<3, 0>(0), first),
                    (FrequencyMemoryAddress::scaled::<3, 3>(0), second),
                    (FrequencyMemoryAddress::scaled::<3, 6>(0), third),
                ] {
                    write(address, with(data), PHY_FREQUENCY_MEMORY_MODE);
                }
            }
            Command::Single { place, data } => write(
                FrequencyMemoryAddress::scaled::<3, 9>(place.to_u8()),
                with(data),
                PHY_FREQUENCY_MEMORY_MODE,
            ),
            Command::Recorded(place) => write(
                FrequencyMemoryAddress::scaled::<2, { PHY_FREQUENCY_I2C_MEMORY_BASE as u32 }>(
                    place.to_u8(),
                ),
                FrequencyMemoryPayload::I2cCommand(word),
                3,
            ),
        }
    }
}

/// The eleven descriptors `phy_freq_i2c_write_set` publishes, in its order, over the three
/// registers' bytes as read.
const fn frequency_i2c_descriptors(
    rfpll_register_0b: u8,
    sdm_register_0: u8,
    front_end_register_3: u8,
) -> [PhyFrequencyI2cDescriptor; 11] {
    use analog_i2c::bbtop::shared_rx_gain_calibration_enable as shared;
    use analog_i2c::sdm::update_enable;
    const fn recorded<const PLACE: usize>(address: Address) -> PhyFrequencyI2cDescriptor {
        PhyFrequencyI2cDescriptor {
            address,
            command: Command::Recorded(Index::constant::<PLACE>()),
        }
    }
    const fn single<const PLACE: usize>(address: Address, data: u8) -> PhyFrequencyI2cDescriptor {
        PhyFrequencyI2cDescriptor {
            address,
            command: Command::Single {
                place: Index::constant::<PLACE>(),
                data,
            },
        }
    }
    // The bit `phy_freq_get_i2c_data` reads from `phy_param[431]`
    // selects the enable set here, and it is set.
    // SOURCE: `phy_param[0x1af]` = 1,
    // BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223.
    let selected =
        placed!(shared::SHARED_RX_GAIN_CALIBRATION_ENABLE, 1).apply(front_end_register_3);
    [
        recorded::<0>(analog_i2c::rfpll::capacitor_low::ADDRESS),
        recorded::<1>(analog_i2c::rfpll::capacitor_high::ADDRESS),
        single::<0>(
            update_enable::ADDRESS,
            placed!(update_enable::UPDATE_ENABLE, 0).apply(sdm_register_0),
        ),
        recorded::<2>(analog_i2c::sdm::low::ADDRESS),
        recorded::<3>(analog_i2c::sdm::lower_middle_byte::ADDRESS),
        recorded::<4>(analog_i2c::sdm::upper_middle_byte::ADDRESS),
        recorded::<5>(analog_i2c::sdm::most_significant_byte::ADDRESS),
        single::<1>(
            update_enable::ADDRESS,
            placed!(update_enable::UPDATE_ENABLE, 1).apply(sdm_register_0),
        ),
        single::<2>(
            analog_i2c::rfpll::capacitor_search_enable::ADDRESS,
            rfpll_register_0b,
        ),
        recorded::<6>(analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS),
        PhyFrequencyI2cDescriptor {
            address: shared::ADDRESS,
            command: Command::Triple([
                selected,
                placed!(shared::SHARED_RX_GAIN_CALIBRATION_ENABLE, 0).apply(front_end_register_3),
                selected,
            ]),
        },
    ]
}

/// `phy_freq_i2c_num_addr`'s table: each descriptor's number address
/// depends on its place alone, not on the bytes read, so the
/// table is built once, here, and checked when the crate is compiled.
pub(crate) const NUMBER_ADDRESSES: PhyFrequencyI2cNumberAddresses = {
    const fn number<const WIDTH: u32>(descriptor: PhyFrequencyI2cDescriptor) -> U32<WIDTH> {
        match U32::new(descriptor.number_address() as u32) {
            Ok(number) => number,
            Err(_) => panic!("a number address fits its field"),
        }
    }
    let [a, b, c, d, e, f, g, h, i, j, k] = frequency_i2c_descriptors(0, 0, 0);
    PhyFrequencyI2cNumberAddresses::new([
        number(a),
        number(b),
        number(c),
        number(d),
        number(e),
        number(f),
        number(g),
        number(h),
        number(i),
        number(j),
        number(k),
    ])
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyChannelFrequencyInitRequest {
    /// Explicit replacement for `phy_param[0x19f]`.
    pub middle_xtal_duty: CrystalDuty,
    /// Explicit replacement for `phy_param[0x1a0]`.
    pub outer_xtal_duty: CrystalDuty,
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
    pub calibration: PhyChannelFrequencyCalibrationOutcome,
    pub i2c: PhyFrequencyI2cOutcome,
}

#[cfg(test)]
mod journal_tests;
#[cfg(test)]
mod tests;
