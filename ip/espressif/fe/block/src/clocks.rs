//! The front end's own clocks, and what lies in a word beside them: the index of the gain's tables
//! and the forced digital gain.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::{
    pbus_memory::TableMemoryIndex,
    registers::{Clocks, table_memory_index_source::ForceDigitalGainEnable, word_0800_opaque},
};

/// A digital gain as the forced one holds it, a signed byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DigitalGain(i8);

impl DigitalGain {
    pub const fn new(gain: i8) -> Self {
        Self(gain)
    }
}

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
    pub fn set_table_base_index(&mut self, index: TableMemoryIndex) {
        self.modify_table_memory_index_source(|w| {
            w.set_base_index(index.byte());
        });
    }

    /// Enable the recovered PHY calibration clock.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_BB_INIT; the complete parent sets this bit
    /// before executing the baseband calibration sequence.
    pub fn enable_calibration_clock(&mut self) {
        self.modify_word_0800_opaque(|w| {
            w.set_bit_2_opaque();
        });
    }

    /// Disable the recovered PHY calibration clock.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_BB_INIT.
    pub fn disable_calibration_clock(&mut self) {
        self.modify_word_0800_opaque(|w| {
            w.clear_bit_2_opaque();
        });
    }

    /// Open the front end's two undocumented clock gates.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_OPEN_FE_BB_CLK; these are the first two
    /// operations of the complete ROM body. The third is a word of the baseband and the fourth
    /// one of the power unit, each its own block's.
    pub fn open(&mut self) {
        // SOURCE(esp32s31): ROM_REV0_PHY_OPEN_FE_BB_CLK.
        self.write_word_0400_opaque(|w| {
            w.set_bits_0_2_opaque(U32::constant::<0x7>())
                .set_bits_5_8_opaque(U32::constant::<0xf>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_OPEN_FE_BB_CLK.
        self.modify_word_0800_opaque(|w| {
            w.set_bits_0_1_opaque(word_0800_opaque::Bits0_1Opaque::Open);
        });
    }

    /// Close the front end's two clock gates.
    ///
    /// SOURCE(esp32s31): BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK, whose third and last operation is a word
    /// of the baseband.
    pub fn close(&mut self) {
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK.
        self.write_word_0400_opaque(|w| {
            w.set_bits_0_2_opaque(U32::constant::<0x0>())
                .set_bits_5_8_opaque(U32::constant::<0x0>());
        });
        // SOURCE(esp32s31): BLOB_LIBPHY_PHY_CLOSE_FE_BB_CLK.
        self.modify_word_0800_opaque(|w| {
            w.set_bits_0_1_opaque(word_0800_opaque::Bits0_1Opaque::Closed);
        });
    }

    /// Set digital-gain forcing before publishing both signed gain bytes.
    /// Disabling retains the supplied gain values for the next calibration.
    pub fn configure_forced_digital_gain(
        &mut self,
        forcing: ForceDigitalGainEnable,
        gain: DigitalGain,
    ) {
        self.modify_table_memory_index_source(|w| {
            w.set_force_digital_gain_enable(forcing);
        });
        self.modify_table_memory_index_source(|w| {
            w.set_forced_digital_gain_0(gain.0.cast_unsigned());
        });
        self.modify_table_memory_index_source(|w| {
            w.set_forced_digital_gain_1(gain.0.cast_unsigned());
        });
    }
}
