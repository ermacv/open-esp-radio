//! The memory of the tables that PBUS plays: its entries, the bounds of its groups, and the
//! records of a gain's entry.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use crate::registers::PbusMemory;

/// Parameter-dependent first PBUS table word (`phy_set_pbus_mem`).
///
/// SOURCE(esp32s31): ROM_REV0_PHY_SET_PBUS_MEM. ROM ORs the parameter byte, shifted
/// to bit 9, into the fixed image without narrowing it first.
pub const fn pbus_memory_parameter_002_data(parameter: u8) -> u32 {
    0x0008_01ff | ((parameter as u32) << 9)
}

/// Parameter-dependent group-eight PBUS table word (`phy_set_pbus_mem`).
///
/// SOURCE(esp32s31): ROM_REV0_PHY_SET_PBUS_MEM. ROM ORs the parameter byte, shifted
/// to bit 12, into the fixed image without narrowing it first. The fixed
/// image is `0x0048_01ff` (`lui a4, 1152; addi a4, a4, 511` at
/// `0x2f82488c`), which the vendor run's journal writes as `0x0048_11ff`
/// with parameter 1.
pub const fn pbus_memory_parameter_014_data(parameter: u8) -> u32 {
    0x0048_01ff | ((parameter as u32) << 12)
}

/// One packed PBUS-memory group boundary.
///
/// Complete rev0 ROM `phy_write_pbus_mem` packs groups 0..11 into six
/// generated `GROUP_BOUNDARY` register words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PbusMemoryGroupBoundary {
    group: Index<12>,
    first_entry: u8,
    last_entry: u8,
}

impl PbusMemoryGroupBoundary {
    /// The boundary of `group`, its first and last entries, when `group` is
    /// one of the twelve: build it in a const item, which then refuses
    /// another.
    pub const fn new(group: u8, first_entry: u8, last_entry: u8) -> Option<Self> {
        match Index::new(group as usize) {
            Ok(group) => Some(Self {
                group,
                first_entry,
                last_entry,
            }),
            Err(_) => None,
        }
    }

    /// The group's first and last entries.
    pub const fn entries(self) -> (u8, u8) {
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
    words: [u32; 3],
    index: TableMemoryIndex,
}

impl core::fmt::Debug for PhyGainMemoryEntry {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("PhyGainMemoryEntry(..)")
    }
}

/// The receive-table initialization's fixed first data word.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM.
const RECEIVE_TABLE_DATA_0: u32 = 0x4020_0000;

impl PhyGainMemoryEntry {
    /// Encode one generated receive-gain entry from semantic calibration data.
    ///
    /// `dc` contains the I and Q calibration components in that order.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM, the receive-gain encoder's
    /// packing of the three data words.
    pub const fn generated_receive(
        index: TableMemoryIndex,
        dc: [u16; 2],
        index_dc: [u16; 2],
        auxiliary: u16,
        encoded_gain: u32,
        mixer_digital_gain: u8,
        parameter_002: u8,
    ) -> Self {
        let [dc_i, dc_q] = dc;
        let [index_dc_i, index_dc_q] = index_dc;
        let data_0 = ((dc_i as u32) << 31)
            | ((dc_q as u32) << 13)
            | ((index_dc_q as u32) << 22)
            | ((auxiliary as u32) & 0x1fff);
        let data_1 = (((encoded_gain >> 4) & 0x7f) << 20)
            | ((encoded_gain & 0x7) << 17)
            | ((index_dc_i as u32) << 8)
            | ((dc_i as u32) >> 1)
            | ((mixer_digital_gain as u32) << 29);
        let data_2 = ((parameter_002 as u32) >> 6)
            | (((encoded_gain >> 15) & 0x7) << 5)
            | (((encoded_gain >> 12) & 0x7) << 2);
        Self {
            words: [data_0, data_1, data_2],
            index,
        }
    }

    /// Encode one fixed-form receive-table initialization entry.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM.
    pub const fn receive_table(index: TableMemoryIndex, parameter_002: u8) -> Self {
        Self {
            words: [
                RECEIVE_TABLE_DATA_0,
                0x0201_0080 | ((parameter_002 as u32) << 29),
                0x0000_00fc | ((parameter_002 as u32) >> 6),
            ],
            index,
        }
    }

    /// Encode one transmit-gain entry from the reviewed table components.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM, the transmit-gain encoder's
    /// packing of the three data words.
    pub const fn transmit(
        index: TableMemoryIndex,
        gain_72: u16,
        gain_64: u16,
        gain_32: u8,
        seed: [u16; 4],
        config: u16,
    ) -> Self {
        let [seed_0, seed_1, seed_2, seed_3] = seed;
        let data_0 = ((config as u32) & 0x1fff)
            | ((seed_2 as u32) << 22)
            | ((seed_1 as u32) << 31)
            | ((seed_3 as u32) << 13);
        let data_1 = 0x1000_0000
            | ((seed_0 as u32) << 8)
            | ((seed_1 as u32) >> 1)
            | ((((gain_64 as u32) >> 6) & 0xff) << 17)
            | (((gain_72 as u32) & 0x7) << 31)
            | (((gain_64 as u32) & 0x3f) << 20);
        let data_2 = 0x0000_7f80
            | (((gain_72 as u32) >> 1) & 0x3)
            | (((gain_72 as u32) >> 1) & 0x1c)
            | ((gain_32 as u32) << 15);
        Self {
            words: [data_0, data_1, data_2],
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
    pub const fn after(self, offset: u8) -> Self {
        Self(self.0.wrapping_add(offset))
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
        let (first, last) = (boundary.first_entry, boundary.last_entry);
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
    pub fn write_entry(&mut self, data: u32, command: PbusMemoryCommand) {
        self.write_data_0(|w| {
            w.set_value(data);
        });
        let index =
            oer_portable_values_bounded::bits::U8::<8>::field_u32::<0>(command.0.get()).get();
        let high =
            oer_portable_values_bounded::bits::U8::<8>::field_u32::<8>(command.0.get()).get();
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
        let [data_0, data_1, data_2] = entry.words;
        self.write_data_0(|w| {
            w.set_value(data_0);
        });
        self.write_data_1(|w| {
            w.set_value(data_1);
        });
        self.write_data_2(|w| {
            w.set_value(data_2);
        });
        self.modify_memory_command(|w| {
            w.set_bits_0_10_opaque(U32::constant::<0>())
                .set_memory_index(entry.index.byte())
                .set_gain_write_or_pbus_command_bit_8();
        });
    }
}
