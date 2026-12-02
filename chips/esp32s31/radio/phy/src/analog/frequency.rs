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

use oer_chips_esp32s31_hal::radio::phy::i2c::Placed;

use crate::analog::{
    i2c::{Address, Field, analog_i2c},
    rfpll::{
        RfpllFrequencyAction, RfpllFrequencyCompletion, RfpllFrequencyFailure,
        RfpllFrequencyOutcome, RfpllFrequencyRequest, RfpllFrequencyTransition,
        calculate_rfpll_sdm,
    },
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

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the bridges of the next commit read it")
)]
mod procedure;
#[cfg_attr(
    not(test),
    expect(unused_imports, reason = "the bridges of the next commit read it")
)]
pub(crate) use procedure::{
    CHANNEL_FREQUENCY_INIT_BOUND, FREQUENCY_I2C_BOUND, cap_memory, channel_frequency_init,
    frequency_i2c, frequency_table,
};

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
    const fn index(self) -> u8 {
        match self {
            Self::CapAndSdm => 0,
            Self::SdmHigh => 1,
            Self::XtalDuty => 2,
        }
    }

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyTableAction {
    WriteMemory {
        entry_index: u8,
        word_index: u8,
        address: FrequencyMemoryAddress,
        value: FrequencyMemoryPayload,
        mode: u8,
    },
    Complete(PhyFrequencyTableOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyTableCompletion {
    pub entry_index: u8,
    pub word_index: u8,
    pub address: FrequencyMemoryAddress,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyTableTransitionError {
    WrongCompletion,
    AlreadyComplete,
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

/// Caller-driven 85-entry frequency-memory publisher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyTableTransition {
    request: PhyFrequencyTableRequest,
    /// The word to write next, `None` once the table is written.
    next: Option<(TableEntry, RecordWord)>,
}

/// Exact non-I/O arithmetic of complete rev0 ROM
/// `phy_get_freq_mem_addr`: `base + index * stride + offset`, retained to the
/// sixteen-bit frequency-memory address domain.
#[cfg(test)]
pub const fn phy_get_freq_mem_addr(base: u32, stride: u32, index: u32, offset: u32) -> u16 {
    base.wrapping_add(index.wrapping_mul(stride))
        .wrapping_add(offset) as u16
}

impl PhyFrequencyTableTransition {
    pub const fn new(request: PhyFrequencyTableRequest) -> Self {
        Self {
            request,
            next: Some((TableEntry::FIRST, RecordWord::CapAndSdm)),
        }
    }

    pub const fn action(self) -> PhyFrequencyTableAction {
        match self.next {
            None => PhyFrequencyTableAction::Complete(PhyFrequencyTableOutcome {
                entries_written: PHY_FREQUENCY_TABLE_ENTRY_COUNT,
                low_frequency_cap: self.request.low_frequency_cap,
                high_frequency_cap: self.request.high_frequency_cap,
            }),
            Some((entry, word)) => {
                let record = phy_frequency_memory_record(self.request, entry.index());
                PhyFrequencyTableAction::WriteMemory {
                    entry_index: entry.index(),
                    word_index: word.index(),
                    address: record_address(entry, word),
                    value: record.word(word),
                    mode: PHY_FREQUENCY_MEMORY_MODE,
                }
            }
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyFrequencyTableCompletion,
    ) -> Result<(), PhyFrequencyTableTransitionError> {
        let Some((entry, word)) = self.next else {
            return Err(PhyFrequencyTableTransitionError::AlreadyComplete);
        };
        if completion.entry_index != entry.index()
            || completion.word_index != word.index()
            || completion.address != record_address(entry, word)
        {
            return Err(PhyFrequencyTableTransitionError::WrongCompletion);
        }

        self.next = match (word.next(), entry.next()) {
            (Some(word), _) => Some((entry, word)),
            (None, Some(entry)) => Some((entry, RecordWord::CapAndSdm)),
            (None, None) => None,
        };
        Ok(())
    }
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyCapMemoryAction {
    ReadMemory {
        entry_index: u8,
        address: FrequencyMemoryAddress,
    },
    WriteMemory {
        entry_index: u8,
        address: FrequencyMemoryAddress,
        value: FrequencyMemoryPayload,
        mode: u8,
    },
    RestoreChannelIndex {
        frequency_index: u8,
    },
    Complete(PhyFrequencyCapMemoryOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyCapMemoryCompletion {
    MemoryRead {
        entry_index: u8,
        address: FrequencyMemoryAddress,
        value: PhyFrequencyMemoryRecordCapAndSdm,
    },
    MemoryWritten {
        entry_index: u8,
        address: FrequencyMemoryAddress,
        mode: u8,
    },
    ChannelIndexRestored {
        frequency_index: u8,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyCapMemoryTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Debug, Eq, PartialEq)]
enum PhyFrequencyCapMemoryStep {
    Read {
        entry: TableEntry,
    },
    /// The corrected word, written with the memory's write mode.
    Write {
        entry: TableEntry,
        value: PhyFrequencyMemoryRecordCapAndSdm,
    },
    RestoreChannelIndex,
    Complete,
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

/// Non-cloneable caller-driven owner of the 85-entry RFPLL cap update.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyFrequencyCapMemoryTransition {
    request: PhyFrequencyCapMemoryRequest,
    step: PhyFrequencyCapMemoryStep,
    /// Entries read so far whose corrected code left the range.
    out_of_range: u8,
}

impl PhyFrequencyCapMemoryTransition {
    pub const fn new(request: PhyFrequencyCapMemoryRequest) -> Self {
        Self {
            request,
            step: PhyFrequencyCapMemoryStep::Read {
                entry: TableEntry::FIRST,
            },
            out_of_range: 0,
        }
    }

    #[inline(always)]
    pub const fn action(&self) -> PhyFrequencyCapMemoryAction {
        match self.step {
            PhyFrequencyCapMemoryStep::Read { entry } => PhyFrequencyCapMemoryAction::ReadMemory {
                entry_index: entry.index(),
                address: record_address(entry, RecordWord::CapAndSdm),
            },
            PhyFrequencyCapMemoryStep::Write { entry, value } => {
                PhyFrequencyCapMemoryAction::WriteMemory {
                    entry_index: entry.index(),
                    address: record_address(entry, RecordWord::CapAndSdm),
                    value: FrequencyMemoryPayload::CapAndSdm(value),
                    mode: PHY_RF_FREQUENCY_MEMORY_WRITE_MODE,
                }
            }
            PhyFrequencyCapMemoryStep::RestoreChannelIndex => {
                PhyFrequencyCapMemoryAction::RestoreChannelIndex {
                    frequency_index: phy_frequency_channel_index(self.request.current_channel),
                }
            }
            PhyFrequencyCapMemoryStep::Complete => {
                PhyFrequencyCapMemoryAction::Complete(PhyFrequencyCapMemoryOutcome {
                    entries_updated: PHY_FREQUENCY_TABLE_ENTRY_COUNT
                        .saturating_sub(self.out_of_range),
                    entries_out_of_range: self.out_of_range,
                    correction: self.request.correction,
                    restored_frequency_index: phy_frequency_channel_index(
                        self.request.current_channel,
                    ),
                })
            }
        }
    }

    #[inline(always)]
    pub fn advance(
        &mut self,
        completion: PhyFrequencyCapMemoryCompletion,
    ) -> Result<(), PhyFrequencyCapMemoryTransitionError> {
        self.step = match (&self.step, completion) {
            (
                PhyFrequencyCapMemoryStep::Read { entry },
                PhyFrequencyCapMemoryCompletion::MemoryRead {
                    entry_index: completed_entry,
                    address,
                    value,
                },
            ) if completed_entry == entry.index()
                && address == record_address(*entry, RecordWord::CapAndSdm) =>
            {
                match phy_frequency_cap_adjusted_word(value, self.request.correction) {
                    Some(value) => PhyFrequencyCapMemoryStep::Write {
                        entry: *entry,
                        value,
                    },
                    // A code outside nine bits is not written; the entry
                    // keeps its tuning.
                    None => {
                        self.out_of_range = self.out_of_range.saturating_add(1);
                        match entry.next() {
                            Some(entry) => PhyFrequencyCapMemoryStep::Read { entry },
                            None => PhyFrequencyCapMemoryStep::RestoreChannelIndex,
                        }
                    }
                }
            }
            (
                PhyFrequencyCapMemoryStep::Write { entry, .. },
                PhyFrequencyCapMemoryCompletion::MemoryWritten {
                    entry_index: completed_entry,
                    address,
                    mode,
                },
            ) if completed_entry == entry.index()
                && address == record_address(*entry, RecordWord::CapAndSdm)
                && mode == PHY_RF_FREQUENCY_MEMORY_WRITE_MODE =>
            {
                match entry.next() {
                    Some(entry) => PhyFrequencyCapMemoryStep::Read { entry },
                    None => PhyFrequencyCapMemoryStep::RestoreChannelIndex,
                }
            }
            (
                PhyFrequencyCapMemoryStep::RestoreChannelIndex,
                PhyFrequencyCapMemoryCompletion::ChannelIndexRestored { frequency_index },
            ) if frequency_index == phy_frequency_channel_index(self.request.current_channel) => {
                PhyFrequencyCapMemoryStep::Complete
            }
            (PhyFrequencyCapMemoryStep::Complete, _) => {
                return Err(PhyFrequencyCapMemoryTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyFrequencyCapMemoryTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyCapMemoryBindingError {
    UnsupportedAction,
}

/// Non-cloneable owner of one RF frequency-memory MMIO transaction.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyFrequencyCapMemoryExternalBinding {
    action: PhyFrequencyCapMemoryMmioAction,
}

/// The actions a binding carries out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyFrequencyCapMemoryMmioAction {
    ReadMemory {
        entry_index: u8,
        address: FrequencyMemoryAddress,
    },
    WriteMemory {
        entry_index: u8,
        address: FrequencyMemoryAddress,
        value: FrequencyMemoryPayload,
        mode: u8,
    },
    RestoreChannelIndex {
        frequency_index: u8,
    },
}

impl PhyFrequencyCapMemoryExternalBinding {
    pub const fn lower(
        action: PhyFrequencyCapMemoryAction,
    ) -> Result<Self, PhyFrequencyCapMemoryBindingError> {
        let action = match action {
            PhyFrequencyCapMemoryAction::ReadMemory {
                entry_index,
                address,
            } => PhyFrequencyCapMemoryMmioAction::ReadMemory {
                entry_index,
                address,
            },
            PhyFrequencyCapMemoryAction::WriteMemory {
                entry_index,
                address,
                value,
                mode,
            } => PhyFrequencyCapMemoryMmioAction::WriteMemory {
                entry_index,
                address,
                value,
                mode,
            },
            PhyFrequencyCapMemoryAction::RestoreChannelIndex { frequency_index } => {
                PhyFrequencyCapMemoryMmioAction::RestoreChannelIndex { frequency_index }
            }
            PhyFrequencyCapMemoryAction::Complete(_) => {
                return Err(PhyFrequencyCapMemoryBindingError::UnsupportedAction);
            }
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyFrequencyCapMemoryAction {
        match self.action {
            PhyFrequencyCapMemoryMmioAction::ReadMemory {
                entry_index,
                address,
            } => PhyFrequencyCapMemoryAction::ReadMemory {
                entry_index,
                address,
            },
            PhyFrequencyCapMemoryMmioAction::WriteMemory {
                entry_index,
                address,
                value,
                mode,
            } => PhyFrequencyCapMemoryAction::WriteMemory {
                entry_index,
                address,
                value,
                mode,
            },
            PhyFrequencyCapMemoryMmioAction::RestoreChannelIndex { frequency_index } => {
                PhyFrequencyCapMemoryAction::RestoreChannelIndex { frequency_index }
            }
        }
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyFrequencyCapMemoryCompletion {
        match self.action {
            PhyFrequencyCapMemoryMmioAction::ReadMemory {
                entry_index,
                address,
            } => {
                let value =
                    oer_chips_esp32s31_hal::radio::phy::frequency::read_memory(registers, address);
                PhyFrequencyCapMemoryCompletion::MemoryRead {
                    entry_index,
                    address,
                    value,
                }
            }
            PhyFrequencyCapMemoryMmioAction::WriteMemory {
                entry_index,
                address,
                value,
                mode,
            } => {
                oer_chips_esp32s31_hal::radio::phy::frequency::write_memory(
                    registers, address, value, mode,
                );
                PhyFrequencyCapMemoryCompletion::MemoryWritten {
                    entry_index,
                    address,
                    mode,
                }
            }
            PhyFrequencyCapMemoryMmioAction::RestoreChannelIndex { frequency_index } => {
                oer_chips_esp32s31_hal::radio::phy::frequency::restore_channel_index(
                    registers,
                    frequency_index,
                );
                PhyFrequencyCapMemoryCompletion::ChannelIndexRestored { frequency_index }
            }
        }
    }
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
pub enum PhyFrequencyI2cAction {
    WriteMasked {
        value: Placed,
    },
    ReadByte {
        address: Address,
    },
    WriteMemory {
        descriptor_index: u8,
        copy_index: u8,
        address: FrequencyMemoryAddress,
        value: FrequencyMemoryPayload,
        mode: u8,
    },
    ConfigureNumberAddresses(PhyFrequencyI2cNumberAddresses),
    Complete(PhyFrequencyI2cOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyI2cCompletion {
    MaskedWrite {
        field: Field,
    },
    ByteRead {
        address: Address,
        value: u8,
    },
    MemoryWrite {
        descriptor_index: u8,
        copy_index: u8,
        address: FrequencyMemoryAddress,
    },
    NumberAddressesConfigured(PhyFrequencyI2cNumberAddresses),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyFrequencyI2cTransitionError {
    WrongCompletion,
    AlreadyComplete,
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
enum PhyFrequencyI2cStep {
    EnableSnapshot,
    ReadRfpll,
    ReadSdm {
        rfpll_register_0b: u8,
    },
    ReadFrontEnd {
        rfpll_register_0b: u8,
        sdm_register_0: u8,
    },
    Memory {
        rfpll_register_0b: u8,
        sdm_register_0: u8,
        front_end_register_3: u8,
        descriptor_index: u8,
        copy_index: u8,
    },
    NumberAddresses {
        rfpll_register_0b: u8,
        sdm_register_0: u8,
        front_end_register_3: u8,
    },
    Complete(PhyFrequencyI2cOutcome),
}

/// Complete caller-driven replacement for both pinned
/// `phy_freq_i2c_data_write(1)` cold publication and
/// `phy_freq_i2c_data_write(0)` retained-wake publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyFrequencyI2cTransition {
    request: PhyFrequencyI2cRequest,
    step: PhyFrequencyI2cStep,
}

impl PhyFrequencyI2cTransition {
    pub const fn new(request: PhyFrequencyI2cRequest) -> Self {
        Self {
            request,
            step: PhyFrequencyI2cStep::EnableSnapshot,
        }
    }

    pub const fn action(self) -> PhyFrequencyI2cAction {
        match self.step {
            PhyFrequencyI2cStep::EnableSnapshot => PhyFrequencyI2cAction::WriteMasked {
                value: placed!(analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE, 1),
            },
            PhyFrequencyI2cStep::ReadRfpll => PhyFrequencyI2cAction::ReadByte {
                address: analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE.address(),
            },
            PhyFrequencyI2cStep::ReadSdm { .. } => PhyFrequencyI2cAction::ReadByte {
                address: analog_i2c::sdm::update_enable::UPDATE_ENABLE.address(),
            },
            PhyFrequencyI2cStep::ReadFrontEnd { .. } => PhyFrequencyI2cAction::ReadByte {
                address: analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE.address(),
            },
            PhyFrequencyI2cStep::Memory {
                rfpll_register_0b,
                sdm_register_0,
                front_end_register_3,
                descriptor_index,
                copy_index,
            } => {
                let descriptor = frequency_i2c_descriptor(
                    descriptor_index,
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3,
                    self.request.front_end_parameter_bit,
                );
                let (address, value, mode) = descriptor.memory_write(copy_index);
                PhyFrequencyI2cAction::WriteMemory {
                    descriptor_index,
                    copy_index,
                    address,
                    value,
                    mode,
                }
            }
            PhyFrequencyI2cStep::NumberAddresses {
                rfpll_register_0b,
                sdm_register_0,
                front_end_register_3,
            } => {
                PhyFrequencyI2cAction::ConfigureNumberAddresses(phy_frequency_i2c_number_addresses(
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3,
                    self.request.front_end_parameter_bit,
                ))
            }
            PhyFrequencyI2cStep::Complete(outcome) => PhyFrequencyI2cAction::Complete(outcome),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyFrequencyI2cCompletion,
    ) -> Result<(), PhyFrequencyI2cTransitionError> {
        self.step = match (self.step, completion) {
            (
                PhyFrequencyI2cStep::EnableSnapshot,
                PhyFrequencyI2cCompletion::MaskedWrite {
                    field: analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE,
                },
            ) => PhyFrequencyI2cStep::ReadRfpll,
            (
                PhyFrequencyI2cStep::ReadRfpll,
                PhyFrequencyI2cCompletion::ByteRead { address, value },
            ) if address == analog_i2c::rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE.address() => {
                PhyFrequencyI2cStep::ReadSdm {
                    rfpll_register_0b: value,
                }
            }
            (
                PhyFrequencyI2cStep::ReadSdm { rfpll_register_0b },
                PhyFrequencyI2cCompletion::ByteRead { address, value },
            ) if address == analog_i2c::sdm::update_enable::UPDATE_ENABLE.address() => {
                PhyFrequencyI2cStep::ReadFrontEnd {
                    rfpll_register_0b,
                    sdm_register_0: value,
                }
            }
            (
                PhyFrequencyI2cStep::ReadFrontEnd {
                    rfpll_register_0b,
                    sdm_register_0,
                },
                PhyFrequencyI2cCompletion::ByteRead { address, value },
            ) if address == analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE.address() => match self
                .request
                .publication
            {
                PhyFrequencyI2cPublication::MemoryAndAddresses => PhyFrequencyI2cStep::Memory {
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3: value,
                    descriptor_index: 0,
                    copy_index: 0,
                },
                PhyFrequencyI2cPublication::AddressesOnly => PhyFrequencyI2cStep::NumberAddresses {
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3: value,
                },
            },
            (
                PhyFrequencyI2cStep::Memory {
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3,
                    descriptor_index,
                    copy_index,
                },
                PhyFrequencyI2cCompletion::MemoryWrite {
                    descriptor_index: completed_descriptor,
                    copy_index: completed_copy,
                    address: completed_address,
                },
            ) => {
                let descriptor = frequency_i2c_descriptor(
                    descriptor_index,
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3,
                    self.request.front_end_parameter_bit,
                );
                let (address, _, _) = descriptor.memory_write(copy_index);
                if descriptor_index != completed_descriptor
                    || copy_index != completed_copy
                    || address != completed_address
                {
                    return Err(PhyFrequencyI2cTransitionError::WrongCompletion);
                }
                if copy_index + 1 != descriptor.memory_write_count() {
                    PhyFrequencyI2cStep::Memory {
                        rfpll_register_0b,
                        sdm_register_0,
                        front_end_register_3,
                        descriptor_index,
                        copy_index: copy_index + 1,
                    }
                } else if descriptor_index == 10 {
                    PhyFrequencyI2cStep::NumberAddresses {
                        rfpll_register_0b,
                        sdm_register_0,
                        front_end_register_3,
                    }
                } else {
                    PhyFrequencyI2cStep::Memory {
                        rfpll_register_0b,
                        sdm_register_0,
                        front_end_register_3,
                        descriptor_index: descriptor_index + 1,
                        copy_index: 0,
                    }
                }
            }
            (
                PhyFrequencyI2cStep::NumberAddresses {
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3,
                },
                PhyFrequencyI2cCompletion::NumberAddressesConfigured(completed),
            ) => {
                let expected = phy_frequency_i2c_number_addresses(
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3,
                    self.request.front_end_parameter_bit,
                );
                if completed != expected {
                    return Err(PhyFrequencyI2cTransitionError::WrongCompletion);
                }
                PhyFrequencyI2cStep::Complete(PhyFrequencyI2cOutcome {
                    rfpll_register_0b,
                    sdm_register_0,
                    front_end_register_3,
                    number_addresses: expected,
                })
            }
            (PhyFrequencyI2cStep::Complete(_), _) => {
                return Err(PhyFrequencyI2cTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyFrequencyI2cTransitionError::WrongCompletion),
        };
        Ok(())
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelFrequencyRfpllPoint {
    Nominal,
    Low,
    High,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelFrequencyInitFailure {
    Rfpll {
        point: PhyChannelFrequencyRfpllPoint,
        failure: RfpllFrequencyFailure,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelFrequencyInitAction {
    ConfigureFrequencyRegisters {
        mode: FrequencyRegisterMode,
    },
    WriteMasked {
        value: Placed,
    },
    WriteByte {
        address: Address,
        value: u8,
    },
    ReadByte {
        address: Address,
    },
    Rfpll {
        point: PhyChannelFrequencyRfpllPoint,
        action: RfpllFrequencyAction,
    },
    Table(PhyFrequencyTableAction),
    I2c(PhyFrequencyI2cAction),
    Complete(PhyChannelFrequencyInitOutcome),
    Failed(PhyChannelFrequencyInitFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelFrequencyInitCompletion {
    FrequencyRegistersConfigured { mode: FrequencyRegisterMode },
    MaskedWrite { field: Field },
    ByteWrite { address: Address },
    ByteRead { address: Address, value: u8 },
    Rfpll(RfpllFrequencyCompletion),
    Table(PhyFrequencyTableCompletion),
    I2c(PhyFrequencyI2cCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyChannelFrequencyInitTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyChannelFrequencyInitStep {
    ConfigureRegisters,
    InitialCapLow,
    InitialCapHigh,
    DisableRfpll,
    Nominal(RfpllFrequencyTransition),
    EnableCapRange {
        nominal: RfpllFrequencyOutcome,
    },
    EnableRfpll {
        nominal: RfpllFrequencyOutcome,
    },
    Low {
        nominal: RfpllFrequencyOutcome,
        transition: RfpllFrequencyTransition,
    },
    High {
        nominal: RfpllFrequencyOutcome,
        low: RfpllFrequencyOutcome,
        transition: RfpllFrequencyTransition,
    },
    ReadSdmUpper {
        nominal: RfpllFrequencyOutcome,
        low: RfpllFrequencyOutcome,
        high: RfpllFrequencyOutcome,
    },
    Table {
        nominal: RfpllFrequencyOutcome,
        low: RfpllFrequencyOutcome,
        high: RfpllFrequencyOutcome,
        transition: PhyFrequencyTableTransition,
    },
    I2c {
        calibration: Option<PhyChannelFrequencyCalibrationOutcome>,
        transition: PhyFrequencyI2cTransition,
    },
    Complete(PhyChannelFrequencyInitOutcome),
    Failed(PhyChannelFrequencyInitFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyChannelFrequencyRfpllAdvance {
    Pending,
    Complete(RfpllFrequencyOutcome),
    Failed(PhyChannelFrequencyInitFailure),
}

/// Caller-driven replacement for the complete pinned
/// `phy_set_chan_freq_hw_init(2, 4)` graph.
///
/// The transition owns the vendor's `phy_param[0xa4]` initialized bit. Every
/// PHY-I2C transaction, RFPLL timer edge, frequency-memory publication, and
/// final number-address register image is externally completed. There is no
/// allocation, internal polling, delay loop, callback, or mutable C state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyChannelFrequencyInitTransition {
    request: PhyChannelFrequencyInitRequest,
    step: PhyChannelFrequencyInitStep,
}

impl PhyChannelFrequencyInitTransition {
    const SDM_REGISTER_SIX: Address = analog_i2c::sdm::low::LOW.address();

    pub const fn new(request: PhyChannelFrequencyInitRequest) -> Self {
        Self {
            request,
            step: PhyChannelFrequencyInitStep::ConfigureRegisters,
        }
    }

    const fn rfpll_transition(self, frequency_code: u16) -> RfpllFrequencyTransition {
        RfpllFrequencyTransition::new(RfpllFrequencyRequest {
            crystal_selector: self.request.crystal_selector,
            frequency_code,
            offset: 0,
        })
    }

    pub const fn action(self) -> PhyChannelFrequencyInitAction {
        match self.step {
            PhyChannelFrequencyInitStep::ConfigureRegisters => {
                PhyChannelFrequencyInitAction::ConfigureFrequencyRegisters {
                    mode: self.request.frequency_register_mode,
                }
            }
            PhyChannelFrequencyInitStep::InitialCapLow => {
                PhyChannelFrequencyInitAction::WriteByte {
                    address: analog_i2c::rfpll::capacitor_low::ADDRESS,
                    value: 0xc8,
                }
            }
            PhyChannelFrequencyInitStep::InitialCapHigh => {
                PhyChannelFrequencyInitAction::WriteMasked {
                    value: placed!(analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH, 0),
                }
            }
            PhyChannelFrequencyInitStep::DisableRfpll => {
                PhyChannelFrequencyInitAction::WriteMasked {
                    value: placed!(
                        analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
                        0
                    ),
                }
            }
            PhyChannelFrequencyInitStep::Nominal(transition) => {
                PhyChannelFrequencyInitAction::Rfpll {
                    point: PhyChannelFrequencyRfpllPoint::Nominal,
                    action: transition.action(),
                }
            }
            PhyChannelFrequencyInitStep::EnableCapRange { .. } => {
                PhyChannelFrequencyInitAction::WriteMasked {
                    value: placed!(
                        analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_LOW,
                        0x3f
                    ),
                }
            }
            PhyChannelFrequencyInitStep::EnableRfpll { .. } => {
                PhyChannelFrequencyInitAction::WriteMasked {
                    value: placed!(
                        analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
                        1
                    ),
                }
            }
            PhyChannelFrequencyInitStep::Low { transition, .. } => {
                PhyChannelFrequencyInitAction::Rfpll {
                    point: PhyChannelFrequencyRfpllPoint::Low,
                    action: transition.action(),
                }
            }
            PhyChannelFrequencyInitStep::High { transition, .. } => {
                PhyChannelFrequencyInitAction::Rfpll {
                    point: PhyChannelFrequencyRfpllPoint::High,
                    action: transition.action(),
                }
            }
            PhyChannelFrequencyInitStep::ReadSdmUpper { .. } => {
                PhyChannelFrequencyInitAction::ReadByte {
                    address: Self::SDM_REGISTER_SIX,
                }
            }
            PhyChannelFrequencyInitStep::Table { transition, .. } => {
                PhyChannelFrequencyInitAction::Table(transition.action())
            }
            PhyChannelFrequencyInitStep::I2c { transition, .. } => {
                PhyChannelFrequencyInitAction::I2c(transition.action())
            }
            PhyChannelFrequencyInitStep::Complete(outcome) => {
                PhyChannelFrequencyInitAction::Complete(outcome)
            }
            PhyChannelFrequencyInitStep::Failed(failure) => {
                PhyChannelFrequencyInitAction::Failed(failure)
            }
        }
    }

    fn advance_rfpll(
        point: PhyChannelFrequencyRfpllPoint,
        transition: &mut RfpllFrequencyTransition,
        completion: RfpllFrequencyCompletion,
    ) -> Result<PhyChannelFrequencyRfpllAdvance, PhyChannelFrequencyInitTransitionError> {
        transition
            .advance(completion)
            .map_err(|_| PhyChannelFrequencyInitTransitionError::WrongCompletion)?;
        match transition.action() {
            RfpllFrequencyAction::Complete(outcome) => {
                Ok(PhyChannelFrequencyRfpllAdvance::Complete(outcome))
            }
            RfpllFrequencyAction::Failed(failure) => Ok(PhyChannelFrequencyRfpllAdvance::Failed(
                PhyChannelFrequencyInitFailure::Rfpll { point, failure },
            )),
            _ => Ok(PhyChannelFrequencyRfpllAdvance::Pending),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyChannelFrequencyInitCompletion,
    ) -> Result<(), PhyChannelFrequencyInitTransitionError> {
        self.step = match (self.step, completion) {
            (
                PhyChannelFrequencyInitStep::ConfigureRegisters,
                PhyChannelFrequencyInitCompletion::FrequencyRegistersConfigured { mode },
            ) if mode == self.request.frequency_register_mode => {
                if self.request.frequency_table_initialized {
                    PhyChannelFrequencyInitStep::I2c {
                        calibration: None,
                        transition: PhyFrequencyI2cTransition::new(PhyFrequencyI2cRequest::cold(
                            self.request.front_end_parameter_bit,
                        )),
                    }
                } else {
                    PhyChannelFrequencyInitStep::InitialCapLow
                }
            }
            (
                PhyChannelFrequencyInitStep::InitialCapLow,
                PhyChannelFrequencyInitCompletion::ByteWrite { address },
            ) if address == analog_i2c::rfpll::capacitor_low::ADDRESS => {
                PhyChannelFrequencyInitStep::InitialCapHigh
            }
            (
                PhyChannelFrequencyInitStep::InitialCapHigh,
                PhyChannelFrequencyInitCompletion::MaskedWrite {
                    field: analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH,
                },
            ) => PhyChannelFrequencyInitStep::DisableRfpll,
            (
                PhyChannelFrequencyInitStep::DisableRfpll,
                PhyChannelFrequencyInitCompletion::MaskedWrite {
                    field: analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
                },
            ) => PhyChannelFrequencyInitStep::Nominal(self.rfpll_transition(0x985)),
            (
                PhyChannelFrequencyInitStep::Nominal(mut transition),
                PhyChannelFrequencyInitCompletion::Rfpll(completion),
            ) => {
                match Self::advance_rfpll(
                    PhyChannelFrequencyRfpllPoint::Nominal,
                    &mut transition,
                    completion,
                )? {
                    PhyChannelFrequencyRfpllAdvance::Complete(nominal) => {
                        PhyChannelFrequencyInitStep::EnableCapRange { nominal }
                    }
                    PhyChannelFrequencyRfpllAdvance::Pending => {
                        PhyChannelFrequencyInitStep::Nominal(transition)
                    }
                    PhyChannelFrequencyRfpllAdvance::Failed(failure) => {
                        PhyChannelFrequencyInitStep::Failed(failure)
                    }
                }
            }
            (
                PhyChannelFrequencyInitStep::EnableCapRange { nominal },
                PhyChannelFrequencyInitCompletion::MaskedWrite {
                    field: analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_LOW,
                },
            ) => PhyChannelFrequencyInitStep::EnableRfpll { nominal },
            (
                PhyChannelFrequencyInitStep::EnableRfpll { nominal },
                PhyChannelFrequencyInitCompletion::MaskedWrite {
                    field: analog_i2c::rfpll::capacitor_high::INITIAL_CONFIGURATION_HIGH,
                },
            ) => PhyChannelFrequencyInitStep::Low {
                nominal,
                transition: self.rfpll_transition(0x960),
            },
            (
                PhyChannelFrequencyInitStep::Low {
                    nominal,
                    mut transition,
                },
                PhyChannelFrequencyInitCompletion::Rfpll(completion),
            ) => {
                match Self::advance_rfpll(
                    PhyChannelFrequencyRfpllPoint::Low,
                    &mut transition,
                    completion,
                )? {
                    PhyChannelFrequencyRfpllAdvance::Complete(low) => {
                        PhyChannelFrequencyInitStep::High {
                            nominal,
                            low,
                            transition: self.rfpll_transition(0x9a0),
                        }
                    }
                    PhyChannelFrequencyRfpllAdvance::Pending => PhyChannelFrequencyInitStep::Low {
                        nominal,
                        transition,
                    },
                    PhyChannelFrequencyRfpllAdvance::Failed(failure) => {
                        PhyChannelFrequencyInitStep::Failed(failure)
                    }
                }
            }
            (
                PhyChannelFrequencyInitStep::High {
                    nominal,
                    low,
                    mut transition,
                },
                PhyChannelFrequencyInitCompletion::Rfpll(completion),
            ) => {
                match Self::advance_rfpll(
                    PhyChannelFrequencyRfpllPoint::High,
                    &mut transition,
                    completion,
                )? {
                    PhyChannelFrequencyRfpllAdvance::Complete(high) => {
                        PhyChannelFrequencyInitStep::ReadSdmUpper { nominal, low, high }
                    }
                    PhyChannelFrequencyRfpllAdvance::Pending => PhyChannelFrequencyInitStep::High {
                        nominal,
                        low,
                        transition,
                    },
                    PhyChannelFrequencyRfpllAdvance::Failed(failure) => {
                        PhyChannelFrequencyInitStep::Failed(failure)
                    }
                }
            }
            (
                PhyChannelFrequencyInitStep::ReadSdmUpper { nominal, low, high },
                PhyChannelFrequencyInitCompletion::ByteRead { address, value },
            ) if address == Self::SDM_REGISTER_SIX => PhyChannelFrequencyInitStep::Table {
                nominal,
                low,
                high,
                transition: PhyFrequencyTableTransition::new(PhyFrequencyTableRequest {
                    parameters: PhyFrequencyTableParameters {
                        crystal_selector: self.request.crystal_selector,
                        middle_xtal_duty: self.request.middle_xtal_duty,
                        outer_xtal_duty: self.request.outer_xtal_duty,
                        sdm_register_six_upper: placed!(analog_i2c::sdm::low::LOW, 0).apply(value),
                    },
                    // The pinned archive redundantly reads each cap immediately
                    // after the corresponding complete RFPLL call. The child
                    // transition already owns those exact final values.
                    low_frequency_cap: low.final_cap,
                    high_frequency_cap: high.final_cap,
                }),
            },
            (
                PhyChannelFrequencyInitStep::Table {
                    nominal,
                    low,
                    high,
                    mut transition,
                },
                PhyChannelFrequencyInitCompletion::Table(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyChannelFrequencyInitTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyFrequencyTableAction::Complete(table) => PhyChannelFrequencyInitStep::I2c {
                        calibration: Some(PhyChannelFrequencyCalibrationOutcome {
                            nominal,
                            low,
                            high,
                            table,
                        }),
                        transition: PhyFrequencyI2cTransition::new(PhyFrequencyI2cRequest::cold(
                            self.request.front_end_parameter_bit,
                        )),
                    },
                    PhyFrequencyTableAction::WriteMemory { .. } => {
                        PhyChannelFrequencyInitStep::Table {
                            nominal,
                            low,
                            high,
                            transition,
                        }
                    }
                }
            }
            (
                PhyChannelFrequencyInitStep::I2c {
                    calibration,
                    mut transition,
                },
                PhyChannelFrequencyInitCompletion::I2c(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyChannelFrequencyInitTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyFrequencyI2cAction::Complete(i2c) => {
                        PhyChannelFrequencyInitStep::Complete(PhyChannelFrequencyInitOutcome {
                            table_was_initialized: self.request.frequency_table_initialized,
                            table_is_initialized: true,
                            calibration,
                            i2c,
                        })
                    }
                    _ => PhyChannelFrequencyInitStep::I2c {
                        calibration,
                        transition,
                    },
                }
            }
            (PhyChannelFrequencyInitStep::Complete(_), _)
            | (PhyChannelFrequencyInitStep::Failed(_), _) => {
                return Err(PhyChannelFrequencyInitTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyChannelFrequencyInitTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests;
