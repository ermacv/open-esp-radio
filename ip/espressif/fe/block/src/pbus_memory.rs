//! The memory of the tables that PBUS plays: its entries, the bounds of its groups, and the
//! records of a gain's entry.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{
    Index,
    bits::{U8, U16, U32},
};

use crate::{
    iq_correction::IqCorrection,
    pbus::{PathValue, TransmitPathSetting, transmit_path_value},
    registers::{
        PbusMemory,
        layouts::{
            PhyPbusMemoryWordPbusData, PhyReceiveGainEntryReceiveData0,
            PhyReceiveGainEntryReceiveData1, PhyReceiveGainEntryReceiveData2,
            PhyTransmitGainEntryTransmitData0, PhyTransmitGainEntryTransmitData1,
            PhyTransmitGainEntryTransmitData2,
        },
    },
};

/// A code of a DC point, the nine bits that the memory and PBUS have for it.
pub type DcCode = U16<9>;

/// The mixer's digital gain, three bits of a receive entry.
pub type MixerDigitalGain = U8<3>;

/// A receive gain as PBUS's commands and the memory take it: the gain's word from bit 12 on, the fine
/// code from bit 4, the step below.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EncodedReceiveGain(u32);

impl EncodedReceiveGain {
    /// A place of a table past its last gain.
    pub const UNSET: Self = Self(0);

    /// The gain of the generator's `word`.
    pub const fn new(word: u32) -> Self {
        Self(word)
    }

    /// The word.
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The step below the fine code.
    const fn step(self) -> U8<3> {
        U8::field_u32::<0>(self.0)
    }

    /// The fine code: six bits of a generated gain, seven where the memory's entry takes them.
    const fn fine<const WIDTH: u32>(self) -> U8<WIDTH> {
        U8::field_u32::<4>(self.0)
    }

    /// The six low bits of the gain's word.
    const fn gain(self) -> U8<6> {
        U8::field_u32::<12>(self.0)
    }

    /// How many bits of the fine code are set: what names the fine DC pair.
    pub const fn fine_bits(self) -> usize {
        self.fine::<6>().get().count_ones() as usize
    }

    /// What the baseband's point is forced to on its second path for the gain: the step over the
    /// fine code.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS_PATHS_20261229 (`phy_pbus_set_rxgain`).
    pub const fn baseband_value(self) -> U16<9> {
        U16::field::<0>(
            U16::<3>::field::<0>(self.step().get() as u16)
                .place::<6>(self.fine::<6>().get() as u16),
        )
    }

    /// What the receiver's point is forced to on its first path for the gain: a one of a meaning
    /// that is not established over the gain.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_PBUS_PATHS_20261229 (`phy_pbus_set_rxgain`).
    pub const fn radio_value(self) -> U16<7> {
        U16::field::<0>(U16::<1>::constant::<1>().place::<6>(self.gain().get() as u16))
    }
}

/// The codes of a transmit gain, as the vendor's three tables hold them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransmitGain {
    /// The radio's setting (`gain_72`).
    pub radio: U8<6>,
    /// The baseband's (`gain_64`).
    pub baseband: U16<9>,
    /// The digital correction of what the two leave (`gain_32`).
    pub digital: u8,
}

/// One word of the PBUS memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PbusMemoryWord(PhyPbusMemoryWordPbusData);

impl PbusMemoryWord {
    /// The word `IMAGE` of the vendor's tables.
    pub const fn constant<const IMAGE: u32>() -> Self {
        const {
            if IMAGE >> 24 != 0 {
                panic!("a word of the PBUS memory has twenty-four bits");
            }
        }
        Self(
            PhyPbusMemoryWordPbusData::ZERO
                .with_bits_0_8_opaque(U16::field_u32::<0>(IMAGE))
                .with_value(U16::field_u32::<9>(IMAGE))
                .with_bits_18_23_opaque(U8::field_u32::<18>(IMAGE)),
        )
    }

    /// The first word of a receive group, with the receive path's setting.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_SET_PBUS_MEM.
    pub const fn receive_path(setting: PathValue) -> Self {
        Self(
            Self::constant::<0x0008_01ff>()
                .0
                .with_value(U16::field::<0>(setting.forced())),
        )
    }

    /// The third word of group eight, with the transmit path's setting as a force test has it.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_SET_PBUS_MEM, which shifts the setting to bit 12.
    pub const fn transmit_path(setting: TransmitPathSetting) -> Self {
        Self(
            Self::constant::<0x0048_01ff>()
                .0
                .with_value(transmit_path_value(setting)),
        )
    }
}

/// One packed PBUS-memory group boundary.
///
/// Complete rev0 ROM `phy_write_pbus_mem` packs groups 0..11 into six
/// generated `GROUP_BOUNDARY` register words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PbusMemoryGroupBoundary {
    group: Index<12>,
    first_entry: Index<256>,
    last_entry: Index<256>,
}

impl PbusMemoryGroupBoundary {
    /// The boundary of `group`, its first and last entries.
    pub const fn new(group: Index<12>, first_entry: Index<256>, last_entry: Index<256>) -> Self {
        Self {
            group,
            first_entry,
            last_entry,
        }
    }

    /// The group's first and last entries.
    pub const fn entries(self) -> (Index<256>, Index<256>) {
        (self.first_entry, self.last_entry)
    }
}

/// One ten-bit PBUS-memory command: the entry's index in its low byte and
/// the two command bits above it.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_PBUS_MEM.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PbusMemoryCommand(U32<10>);

impl PbusMemoryCommand {
    /// The command `command`, when it fits ten bits: build it in a const
    /// item, which then refuses a wider one.
    pub const fn new(command: u16) -> Option<Self> {
        match U32::new(command as u32) {
            Ok(bits) => Some(Self(bits)),
            Err(_) => None,
        }
    }

    /// The command.
    pub const fn get(self) -> u16 {
        self.0.to_u16()
    }
}

/// One complete gain-memory entry: its three data words and its index.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct PhyGainMemoryEntry {
    words: EntryWords,
    index: TableMemoryIndex,
}

/// The three data words of an entry, in the one of its two forms.
#[derive(Clone, Copy, Eq, PartialEq)]
enum EntryWords {
    Receive(
        PhyReceiveGainEntryReceiveData0,
        PhyReceiveGainEntryReceiveData1,
        PhyReceiveGainEntryReceiveData2,
    ),
    Transmit(
        PhyTransmitGainEntryTransmitData0,
        PhyTransmitGainEntryTransmitData1,
        PhyTransmitGainEntryTransmitData2,
    ),
}

impl core::fmt::Debug for PhyGainMemoryEntry {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("PhyGainMemoryEntry(..)")
    }
}

/// The gain that every entry of the receive table's initialization has: every bit of its word and the
/// fine code 0x20.
///
/// SOURCE(esp32s31): BLOB_S31_RX_GAIN_ENTRY_20261229 (`phy_rx_table_init`).
const TABLE_GAIN: EncodedReceiveGain = EncodedReceiveGain::new(0x0003_f200);

/// The middle of a DC point's nine bits.
const MIDDLE: DcCode = DcCode::constant::<0x100>();

/// A DC point's code apart as an entry has it: its eight upper bits and its lowest.
const fn split(code: DcCode) -> (u8, bool) {
    (
        U8::<8>::field_u16::<1>(code.get()).get(),
        U16::<1>::field::<0>(code.get()).get() != 0,
    )
}

impl PhyGainMemoryEntry {
    /// The receive entry of a gain, from its calibration.
    ///
    /// `dc` is the DC point that the gain's fine code selects and `index_dc` that of its base gain,
    /// each the I code and the Q.
    ///
    /// SOURCE(esp32s31): BLOB_S31_RX_GAIN_ENTRY_20261229.
    pub const fn generated_receive(
        index: TableMemoryIndex,
        dc: [DcCode; 2],
        index_dc: [DcCode; 2],
        auxiliary: IqCorrection,
        encoded_gain: EncodedReceiveGain,
        mixer_digital_gain: MixerDigitalGain,
        receive_path: PathValue,
    ) -> Self {
        let [dc_i, dc_q] = dc;
        let [index_dc_i, index_dc_q] = index_dc;
        let (dc_i_high, dc_i_low) = split(dc_i);
        let (gain, phase) = auxiliary.fields();
        Self {
            words: EntryWords::Receive(
                PhyReceiveGainEntryReceiveData0::ZERO
                    .with_iq_phase(phase)
                    .with_iq_gain(gain)
                    .with_dc_q(dc_q)
                    .with_index_dc_q(index_dc_q)
                    .with_dc_i_low_assigned(dc_i_low),
                PhyReceiveGainEntryReceiveData1::ZERO
                    .with_dc_i_high(dc_i_high)
                    .with_index_dc_i(index_dc_i)
                    .with_step(encoded_gain.step())
                    .with_fine(encoded_gain.fine())
                    .with_mixer_digital_gain(mixer_digital_gain),
                PhyReceiveGainEntryReceiveData2::ZERO
                    .with_path_high(U8::field::<6>(receive_path.get()))
                    .with_gain(encoded_gain.gain()),
            ),
            index,
        }
    }

    /// The entry of the receive table's initialization: the setting's low bits lie where a
    /// generated entry has the mixer's digital gain.
    ///
    /// SOURCE(esp32s31): BLOB_S31_RX_GAIN_ENTRY_20261229 (`phy_rx_table_init`).
    pub const fn receive_table(index: TableMemoryIndex, receive_path: PathValue) -> Self {
        Self::generated_receive(
            index,
            [MIDDLE; 2],
            [MIDDLE; 2],
            IqCorrection::NONE,
            TABLE_GAIN,
            U8::field::<0>(receive_path.get()),
            receive_path,
        )
    }

    /// The transmit entry of a gain. `seed` is the row of DC codes of the gain's baseband setting:
    /// DCO A and B on the first path, then on the second.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_TX_GAIN_MEM_NEW.
    pub const fn transmit(
        index: TableMemoryIndex,
        gain: TransmitGain,
        seed: [DcCode; 4],
        config: IqCorrection,
    ) -> Self {
        let TransmitGain {
            radio,
            baseband,
            digital,
        } = gain;
        let [a_first, b_first, a_second, b_second] = seed;
        let (b_first_high, b_first_low) = split(b_first);
        let (iq_gain, iq_phase) = config.fields();
        Self {
            words: EntryWords::Transmit(
                PhyTransmitGainEntryTransmitData0::ZERO
                    .with_iq_phase(iq_phase)
                    .with_iq_gain(iq_gain)
                    .with_dco_b_second(b_second)
                    .with_dco_a_second(a_second)
                    .with_dco_b_first_low_assigned(b_first_low),
                PhyTransmitGainEntryTransmitData1::ZERO
                    .with_dco_b_first_high(b_first_high)
                    .with_dco_a_first(a_first)
                    .with_baseband_high(U8::field_u16::<6>(baseband.get()))
                    .with_baseband_low(U8::field_u16::<0>(baseband.get()))
                    .with_bit_28_opaque()
                    .with_radio_low_assigned(U8::<1>::field::<0>(radio.get()).get() != 0),
                PhyTransmitGainEntryTransmitData2::ZERO
                    .with_radio_high(U8::field::<1>(radio.get()))
                    .with_bits_7_14_opaque(u8::MAX)
                    .with_digital(digital),
            ),
            index,
        }
    }
}

/// An entry's index in the shared table memory: the byte of
/// `MEMORY_COMMAND.MEMORY_INDEX`, an eight-bit field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableMemoryIndex(u8);

impl TableMemoryIndex {
    /// The entry of the number `index`.
    pub const fn new(index: u8) -> Self {
        Self(index)
    }

    /// The entry `offset` places after this one (the table's base index):
    /// their sum in the field's eight bits, wrapping past 255 as the
    /// vendor's byte arithmetic does.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_TX_CFR_MEM (complete S31
    /// `libphy.a[phy_tx_gain.o]::phy_set_tx_cfr_mem`: the base byte read
    /// from `TABLE_MEMORY_INDEX_SOURCE.BASE_INDEX` plus the entry's number,
    /// placed in the eight-bit `MEMORY_INDEX` field).
    pub const fn after(self, offset: Index<256>) -> Self {
        Self(self.0.wrapping_add(offset.to_u8()))
    }

    /// The field's byte.
    pub const fn byte(self) -> u8 {
        self.0
    }
}

impl<P: Placement> PbusMemory<P> {
    /// Restore one packed PBUS-memory group boundary without rewriting table
    /// memory.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_PBUS_MEM. Group `2k` takes the even pair and
    /// group `2k + 1` the odd pair of boundary word `k`.
    pub fn set_group_boundary(&mut self, boundary: PbusMemoryGroupBoundary) {
        // Twelve groups halve to six words: the residue is the quotient itself.
        let word = Index::<6>::residue(boundary.group.get() / 2);
        let (first, last) = (boundary.first_entry.to_u8(), boundary.last_entry.to_u8());
        if boundary.group.get().is_multiple_of(2) {
            self.modify_group_boundary(word, |w| {
                w.set_even_group_first_entry(first)
                    .set_even_group_last_entry(last);
            });
        } else {
            self.modify_group_boundary(word, |w| {
                w.set_odd_group_first_entry(first)
                    .set_odd_group_last_entry(last);
            });
        }
    }

    /// Publish one PBUS-memory entry in the ROM's order; the boundary that a group's first entry
    /// publishes before it is [`Self::set_group_boundary`]'s.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_PBUS_MEM. The command is ten bits: its low byte
    /// is the memory index, its bits 8 and 9 the two command bits.
    pub fn write_entry(&mut self, data: PbusMemoryWord, command: PbusMemoryCommand) {
        self.write_data_0(|w| {
            w.set_value_pbus_data(data.0);
        });
        let index = U8::<8>::field_u32::<0>(command.0.get()).get();
        let high = U8::<8>::field_u32::<8>(command.0.get()).get();
        self.modify_memory_command(|w| {
            w.set_memory_index(index)
                .assign_gain_write_or_pbus_command_bit_8(high & 1 != 0)
                .assign_pbus_command_bit_9(high & 2 != 0);
        });
    }

    /// Publish one TX-CFR entry and its complete set/clear commit pulse.
    pub fn write_tx_cfr_entry(&mut self, data: u32, index: TableMemoryIndex) {
        self.write_data_0(|w| {
            w.set_value(data);
        });
        self.modify_memory_command(|w| {
            w.set_memory_index(index.byte());
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_TX_CFR_MEM, S31_ESP_PACS_SVD.
        self.modify_memory_command(|w| {
            w.set_tx_cfr_commit();
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_TX_CFR_MEM, S31_ESP_PACS_SVD.
        self.modify_memory_command(|w| {
            w.clear_tx_cfr_commit();
        });
    }

    /// Publish one three-word gain-memory entry in complete ROM order.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM. The final RMW clears the low command
    /// field, writes the index and sets gain-write.
    pub fn write_gain_entry(&mut self, entry: PhyGainMemoryEntry) {
        match entry.words {
            EntryWords::Receive(data_0, data_1, data_2) => {
                self.write_data_0(|w| {
                    w.set_value_receive_data_0(data_0);
                });
                self.write_data_1(|w| {
                    w.set_value_receive_data_1(data_1);
                });
                self.write_data_2(|w| {
                    w.set_value_receive_data_2(data_2);
                });
            }
            EntryWords::Transmit(data_0, data_1, data_2) => {
                self.write_data_0(|w| {
                    w.set_value_transmit_data_0(data_0);
                });
                self.write_data_1(|w| {
                    w.set_value_transmit_data_1(data_1);
                });
                self.write_data_2(|w| {
                    w.set_value_transmit_data_2(data_2);
                });
            }
        }
        self.modify_memory_command(|w| {
            w.set_bits_0_10_opaque(U32::constant::<0>())
                .set_memory_index(entry.index.byte())
                .set_gain_write_or_pbus_command_bit_8();
        });
    }
}
