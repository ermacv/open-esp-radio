//! Owned access to the shared ESP32-S31 PHY table-memory aperture.

pub use crate::types::PhyForcedPowerIndex;
use crate::{phy_blocks, phy_blocks_mut, system::owner::SharedPhyAccess};

pub mod ops;

pub use ops::{
    PbusMemoryCommand, PbusMemoryGroupBoundary, PhyGainMemoryEntry, pbus_memory_parameter_002_data,
    pbus_memory_parameter_014_data,
};

/// Publish one entry of the PBUS-memory table.
///
/// Basis: complete rev0 ROM `phy_write_pbus_mem` at `0x2f82_4634`, size
/// `0x16a`. On the first entry of a group it performs one packed-boundary
/// RMW, then writes `DATA_0`, then replaces the ten-bit command. The PAC
/// preserves that exact access order and performs no polling.
pub fn program_pbus_memory_entry(
    registers: &mut impl SharedPhyAccess,
    boundary: Option<PbusMemoryGroupBoundary>,
    data: u32,
    command: PbusMemoryCommand,
) {
    ops::program_pbus_memory_entry(
        &mut phy_blocks_mut(registers).phy_memory,
        boundary,
        data,
        command,
    )
}

/// `phy_set_pbus_reg`, whole: the six packed boundary words of the
/// PBUS memory's twelve groups, each stored whole, without a read, in
/// their order, without rewriting the table's entries.
///
/// SOURCE: ROM_REV0_PHY_SET_PBUS_REG (the retained wake's call; six whole
/// stores of the boundaries the table's programming published). The
/// images are the policy's `restore_pbus_group_boundary_0..5`.
pub fn restore_pbus_memory_group_boundaries(registers: &mut impl SharedPhyAccess) {
    ops::restore_pbus_memory_group_boundaries(&mut phy_blocks_mut(registers).phy_memory)
}

/// Sample the shared CFR/gain-memory base index once.
///
/// Basis: complete S31 `libphy.a[phy_tx_gain.o]::phy_set_tx_cfr_mem` and
/// `phy_set_tx_gain_mem_new`. Both read the generated
/// `TABLE_MEMORY_INDEX_SOURCE.BASE_INDEX` field exactly once before
/// publishing any table entry.
pub fn read_table_memory_base_index(registers: &impl SharedPhyAccess) -> TableMemoryIndex {
    TableMemoryIndex(ops::read_table_memory_base_index(
        &phy_blocks(registers).phy_clock_oracle,
    ))
}

/// Configure the shared CFR/gain-memory base index.
///
/// Basis: complete rev0 ROM `phy_fe_reg_init` at `0x2f82_7740`. Its fifth
/// fresh-read RMW replaces exactly the generated base-index field with
/// `0xa0`. Complete S31 CFR and gain publishers later sample that same byte.
pub fn configure_table_memory_base_index(registers: &mut impl SharedPhyAccess, index: u8) {
    ops::configure_table_memory_base_index(&mut phy_blocks_mut(registers).phy_clock_oracle, index);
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
    /// SOURCE: BLOB_LIBPHY_PHY_SET_TX_CFR_MEM (complete S31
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

/// Publish one TX-CFR memory entry and its complete commit pulse.
///
/// Basis: complete S31 `libphy.a[phy_tx_gain.o]::phy_set_tx_cfr_mem`, size
/// `0x76`. The body writes `DATA_0`, replaces only the index, then performs
/// fresh-read set and clear RMW operations on the commit bit.
pub fn program_tx_cfr_entry(
    registers: &mut impl SharedPhyAccess,
    data: u32,
    index: TableMemoryIndex,
) {
    ops::program_tx_cfr_entry(
        &mut phy_blocks_mut(registers).phy_memory,
        data,
        index.byte(),
    );
}

/// Publish one opaque PAC-encoded gain-memory entry.
///
/// Basis: complete rev0 ROM `phy_write_gain_mem` at `0x2f82_74f0`, size
/// `0x2a`. The PAC writes all three private data words in order, clears the
/// low command field, writes the index, sets gain-write, and preserves the
/// upper fields in one final RMW.
pub fn program_gain_memory_entry(registers: &mut impl SharedPhyAccess, entry: PhyGainMemoryEntry) {
    ops::program_gain_memory_entry(&mut phy_blocks_mut(registers).phy_memory, entry);
}

#[cfg(test)]
mod tests;
