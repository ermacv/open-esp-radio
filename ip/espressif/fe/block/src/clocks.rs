//! The index of the gain's tables, which lies in a word of the front end's clocks' division.

use oer_portable_machine_mmio::Placement;

use crate::{pbus_memory::TableMemoryIndex, registers::Clocks};

impl<P: Placement> Clocks<P> {
    /// The base index of the tables of the transmit filter and of the gains, read once.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_TX_CFR_MEM, BLOB_LIBPHY_PHY_SET_TX_GAIN_MEM_NEW: the
    /// vendor reads the index that `phy_fe_reg_init` writes (ROM_REV0_PHY_FE_REG_INIT) to address
    /// its tables, as does rev0 ROM `phy_set_tx_gain_mem` (Blobray `register-accesses`).
    pub fn table_base_index(&self) -> TableMemoryIndex {
        TableMemoryIndex::new(self.read_table_memory_index_source().base_index())
    }

    /// Replace the base index with one fresh read-modify-write.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_FE_REG_INIT.
    pub fn set_table_base_index(&mut self, index: u8) {
        self.modify_table_memory_index_source(|w| {
            w.set_base_index(index);
        });
    }
}
