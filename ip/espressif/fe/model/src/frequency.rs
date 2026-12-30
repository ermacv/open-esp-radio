//! The frequency synthesizer's memory and channel control as a device model
//! for the journal of register accesses: told of the writes of its words,
//! it holds the memory's words and the read result its read pulse latched,
//! and knows when the last switch began; every other word reads as written. It
//! reads a written field through the PAC's host placement over a copy of
//! the word; the data word is write-only, so its two fields are taken by
//! the generated masks.

use core::cell::Cell;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::readiness::{Begun, Readiness};
use oer_ip_espressif_fe_block::frequency::FrequencyMemoryAddress;
use oer_ip_espressif_fe_block::registers::{
    Frequency, SIZE, frequency_control, frequency_memory_data, frequency_memory_read_control,
    frequency_memory_read_result, frequency_parameter_1_status, i2c_number_control,
};
use oer_portable_machine_model::{BlockWords, Read, Write, offset};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::bits::U32;

/// The mode in which a read of the memory latches its word: the device's
/// rule, stated here apart from the driver's constant, so that a driver
/// that wrote another mode fails the model.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
const LATCHING_READ_MODE: U32<2> = U32::constant::<2>();

/// The first record's address in the memory and a record's bytes: the
/// capacitor's two, the SDM's four, the crystal's duty.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL.
const FIRST_RECORD: u16 = 0x20;
const RECORD_BYTES: u16 = 7;

/// The words of the front-end block a copy holds: the block's window.
const FE_WORDS: usize = SIZE / 4;

/// One word of the frequency memory as its device holds it: the data and
/// the mode written with it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct MemoryWord {
    /// The data written: its 24 bits.
    pub data: u32,
    /// The mode written with the data.
    pub mode: u8,
}

impl MemoryWord {
    /// What the data word `word` stores.
    fn of(word: u32) -> Self {
        use frequency_memory_data::{DATA_START, DATA_WIDTH, MODE_START, MODE_WIDTH};
        Self {
            data: U32::<DATA_WIDTH>::field::<DATA_START>(word).get(),
            mode: U32::<MODE_WIDTH>::field::<MODE_START>(word).to_u8(),
        }
    }
}

/// How long behind a channel's switch the synthesizer is ready, by one board: 11 us of settles, then 19
/// reads with a microsecond between.
///
/// SOURCE(esp32s31): HW_S31_SYNTHESIZER_READY_BEHIND_A_SWITCH_20261230.
pub const READY_BEHIND_A_SWITCH: Duration = Duration::from_micros(30);

/// The frequency synthesizer's memory and channel control.
///
/// - A write of the data word holds its data and mode for the next store.
/// - A write of the control word with its memory write pulse set stores
///   them at the address the word's two address fields carry.
/// - A write of the read control word with its read pulse set, the
///   number control's read mode the RF read's, latches the data stored at
///   that address into the read result; an address never written latches
///   `unwritten` (made up for a test: the memory's content before a run).
///   The mode is not part of the result (made up for a test).
/// - The control word's channel index is the one selected.
/// - A write of the control word with its switch pulse set, hardware frequency
///   updates permitted, takes the selected entry's record to the
///   analog registers ([`FrequencySynthesizer::switched_to_by`]).
/// - The parameter status's frequency-ready field reads as its
///   [`Readiness`] says, by the time since the last switch, or since the run's
///   start before the first; the word's other fields as written. With none given
///   the word is left to the run's other answers.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_i2c_mem_write`: the
/// address, the data word, the pulse set then cleared;
/// `phy_read_rf_freq_mem`: the address, read mode 2, the read pulse set
/// then cleared, the result's read; `phy_pll_cap_mem_update` reads each
/// entry's first word back as the record it wrote),
/// HW19_S31_FREQUENCY_SELECTION_20261027.
pub struct FrequencySynthesizer {
    /// What the read result latches at an address never written.
    unwritten: u32,
    /// When the frequency-ready field reads ready; none where the run does not say it.
    readiness: Option<Readiness>,
    /// The words stored, by address.
    memory: Cell<BTreeMap<u16, MemoryWord>>,
    /// The read result the last read pulse latched; none before the first.
    result: Cell<Option<u32>>,
    /// The channel switches the control word's pulse started.
    switches: Begun,
}

impl core::fmt::Debug for FrequencySynthesizer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FrequencySynthesizer")
            .field("unwritten", &self.unwritten)
            .field("result", &self.result.get())
            .finish_non_exhaustive()
    }
}

impl FrequencySynthesizer {
    /// The memory with no word stored, each address latching `unwritten`, which the result reads before
    /// the first latch too, its readiness unanswered: a run that reads it says it.
    pub const fn new(unwritten: u32) -> Self {
        Self::with(unwritten, None)
    }

    /// The memory with no word stored, each address latching `unwritten`,
    /// the frequency ready as `readiness` says.
    pub const fn with_readiness(unwritten: u32, readiness: Readiness) -> Self {
        Self::with(unwritten, Some(readiness))
    }

    const fn with(unwritten: u32, readiness: Option<Readiness>) -> Self {
        Self {
            unwritten,
            readiness,
            memory: Cell::new(BTreeMap::new()),
            result: Cell::new(None),
            switches: Begun::none(),
        }
    }

    /// The word stored at `address`, none if none was.
    pub fn word(&self, address: FrequencyMemoryAddress) -> Option<MemoryWord> {
        let memory = self.memory.take();
        let word = memory.get(&address.get()).copied();
        self.memory.set(memory);
        word
    }

    /// Every word stored, by address in ascending order.
    pub fn words(&self) -> Vec<(FrequencyMemoryAddress, MemoryWord)> {
        let memory = self.memory.take();
        let words = memory
            .iter()
            .filter_map(|(&address, &word)| Some((FrequencyMemoryAddress::new(address)?, word)))
            .collect();
        self.memory.set(memory);
        words
    }

    /// The channel index that the control word `control` selects.
    pub fn channel_of(control: u32) -> Option<u8> {
        let mut words = [0; FE_WORDS];
        let block = Self::over(&mut words, offset!(frequency_control::OFFSET), control)?;
        Some(block.read_frequency_control().channel_index())
    }

    /// The bytes that `write` makes the hardware take to the analog registers: the selected entry's
    /// record, low byte first, for a write of the control word that
    /// pulses the channel switch while hardware frequency updates are
    /// permitted. None where a word of the record was never stored.
    ///
    /// SOURCE(esp32s31): a guess that no run has asked on purpose. For it: the vendor
    /// stores beside the records a list of commands that names seven analog
    /// registers in the record's order (ROM_REV0_PHY_FREQUENCY_CHANNEL,
    /// `phy_freq_get_i2c_data`), and at a registration's end the board's SDM
    /// registers hold the code of its channel, 2462 MHz, where the last code
    /// that software wrote is 2464 MHz's
    /// (HW_S31_SDM_HOLDS_THE_CHANNEL_20261226).
    pub fn switched_to_by(&self, write: &Write) -> Option<[u8; 7]> {
        if write.offset != offset!(frequency_control::OFFSET) {
            return None;
        }
        let mut words = [0; FE_WORDS];
        let control = Self::over(&mut words, write.offset, write.word)?.read_frequency_control();
        if !control.channel_switch_pulse()
            || control.hardware_frequency_disable()
                != frequency_control::HardwareFrequencyDisable::Hardware
        {
            return None;
        }
        let record = u16::from(control.channel_index())
            .checked_mul(RECORD_BYTES)?
            .checked_add(FIRST_RECORD)?;
        let word = |at: u16| {
            let address = FrequencyMemoryAddress::new(record.checked_add(at)?)?;
            Some(self.word(address)?.data.to_le_bytes())
        };
        let [cap_low, cap_high, sdm_low, _] = word(0)?;
        let [lower_middle, upper_middle, most_significant, _] = word(3)?;
        let [duty, ..] = word(6)?;
        Some([
            cap_low,
            cap_high,
            sdm_low,
            lower_middle,
            upper_middle,
            most_significant,
            duty,
        ])
    }

    /// The block over `words`, which hold `word` at `offset`.
    fn over(
        words: &mut [u32; FE_WORDS],
        offset: Offset,
        word: u32,
    ) -> Option<Frequency<oer_portable_machine_mmio::Host<'_>>> {
        *words.get_mut(usize::try_from(offset.get() / 4).ok()?)? = word;
        Frequency::host(words).ok()
    }

    /// The address that the control word `control` carries.
    fn address(control: u32) -> Option<FrequencyMemoryAddress> {
        let mut words = [0; FE_WORDS];
        let block = Self::over(&mut words, offset!(frequency_control::OFFSET), control)?;
        let control = block.read_frequency_control();
        // The high bit stands above the low field in the address.
        use frequency_control::{MEMORY_ADDRESS_HIGH_WIDTH, MEMORY_ADDRESS_LOW_WIDTH};
        let high = if control.memory_address_high() {
            U32::<MEMORY_ADDRESS_HIGH_WIDTH>::ONES
        } else {
            U32::<MEMORY_ADDRESS_HIGH_WIDTH>::ZERO
        };
        let address = high.place::<MEMORY_ADDRESS_LOW_WIDTH>(control.memory_address_low().get());
        FrequencyMemoryAddress::new(u16::try_from(address).ok()?)
    }

    /// Told of `write` over the words of `held`: a write of the control or the read control word.
    pub fn written(&self, held: &BlockWords<'_>, write: &Write) {
        let mut words = [0; FE_WORDS];
        match write.offset {
            at if at == offset!(frequency_control::OFFSET) => {
                let Some(block) = Self::over(&mut words, write.offset, write.word) else {
                    return;
                };
                if block.read_frequency_control().channel_switch_pulse() {
                    self.switches.begin(write.now);
                }
                if block.read_frequency_control().memory_write_pulse() {
                    let Some(address) = Self::address(write.word) else {
                        return;
                    };
                    let mut memory = self.memory.take();
                    memory.insert(
                        address.get(),
                        MemoryWord::of(held.word(offset!(frequency_memory_data::OFFSET))),
                    );
                    self.memory.set(memory);
                }
            }
            at if at == offset!(frequency_memory_read_control::OFFSET) => {
                let Some(block) = Self::over(&mut words, write.offset, write.word) else {
                    return;
                };
                if !block.read_frequency_memory_read_control().read_pulse() {
                    return;
                }
                let mut number = [0; FE_WORDS];
                let Some(numbers) = Self::over(
                    &mut number,
                    offset!(i2c_number_control::OFFSET),
                    held.word(offset!(i2c_number_control::OFFSET)),
                ) else {
                    return;
                };
                if numbers.read_i2c_number_control().memory_read_mode() != LATCHING_READ_MODE {
                    return;
                }
                let Some(address) = Self::address(held.word(offset!(frequency_control::OFFSET)))
                else {
                    return;
                };
                let latched = self.word(address).map_or(self.unwritten, |word| word.data);
                self.result.set(Some(latched));
            }
            _ => {}
        }
    }

    /// `read` comes: what the device holds then in a word of its own is put into `block`.
    pub fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if let Some((said, word)) = self.found(read) {
            block.put(read.offset, said, word);
        }
    }

    /// The word `read` finds if it is the read result behind a read pulse that latched one, or the
    /// parameter status.
    fn found(&self, read: &Read) -> Option<(u32, u32)> {
        match read.offset {
            at if at == offset!(frequency_memory_read_result::OFFSET) => {
                Some((u32::MAX, self.result.get().unwrap_or(self.unwritten)))
            }
            at if at == offset!(frequency_parameter_1_status::OFFSET) => {
                let ready = self.switches.is_ready_or_was(self.readiness?, read.now);
                use frequency_parameter_1_status::FREQUENCY_READY_MASK;
                Some((
                    FREQUENCY_READY_MASK,
                    if ready { FREQUENCY_READY_MASK } else { 0 },
                ))
            }
            _ => None,
        }
    }
}
