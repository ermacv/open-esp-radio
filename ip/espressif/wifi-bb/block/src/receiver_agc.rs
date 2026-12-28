//! The gain control's words of the receive block, each operation with the main block's words that the
//! vendor's body writes between them.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use crate::{
    clocked::Clocked,
    registers::{self, Agc, ReceiverAgc},
};

impl<P: Placement> Clocked<'_, ReceiverAgc<P>> {
    /// Apply all fourteen internal MMIO edges of `phy_bb_agc_reg_update`: twelve words stored whole
    /// and two fields.
    ///
    /// SOURCE(esp32s31): ROM_REV0_PHY_AGC; of the window's word BLOB_BX16_ROM_11B_WINDOW_IMAGE_20261027 too.
    pub fn update(&mut self, agc: &mut Agc<P>) {
        self.division.write_word_1070_opaque(|w| {
            w.set_bits_0_31_opaque(0x0000_08c7);
        });
        agc.write_word_08a4_opaque(|w| {
            w.set_bits_0_31_opaque(0x0001_721f);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.division.modify_rx_11b_mode_control(|w| {
            w.clear_bit_26_opaque();
        });
        self.division.write_word_1010_opaque(|w| {
            w.set_bits_0_31_opaque(0x0008_52a1);
        });
        self.division.write_word_1018_opaque(|w| {
            w.set_bits_0_31_opaque(0x0060_0030);
        });
        self.division.write_word_101c_opaque(|w| {
            w.set_bits_0_31_opaque(0x0100_00a0);
        });
        self.division.write_word_1020_opaque(|w| {
            w.set_bits_0_31_opaque(0x0000_0180);
        });
        self.division.write_word_1028_opaque(|w| {
            w.set_bits_0_31_opaque(0xc040_3020);
        });
        self.division.write_word_102c_opaque(|w| {
            w.set_bits_0_31_opaque(0x0100_0080);
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.division.modify_agc_update_8078_control(|w| {
            w.set_bits_20_22_opaque(U32::constant::<0x7>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC: the whole word `0xfe3fe1fe`, stored
        // without a read.
        agc.store_rx_11b_path_control_0(registers::rx_11b_path_control_0::Whole {
            rx_sense: 0xfe,
            bits_8_13_opaque: U32::constant::<0x21>(),
            bits_14_15_opaque: U32::constant::<0x3>(),
            bits_16_21_opaque: U32::constant::<0x3f>(),
            bits_22_31_opaque: U32::constant::<0x3f8>(),
        });
        agc.write_word_0048_opaque(|w| {
            w.set_bits_0_31_opaque(0xff7d_a4f3);
        });
        agc.store_rx_11b_window_control(registers::rx_11b_window_control::Whole {
            bits_0_8_opaque: U32::constant::<0x1c8>(),
            bits_9_31_opaque: U32::constant::<0x35663>(),
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC: the whole word `0xb2208553`, stored
        // without a read.
        agc.store_rx_11b_path_control_1(registers::rx_11b_path_control_1::Whole {
            bits_0_3_opaque: U32::constant::<0x3>(),
            bits_4_9_opaque: U32::constant::<0x15>(),
            bits_10_15_opaque: U32::constant::<0x21>(),
            rx_sense: 0x20,
            bits_24_31_opaque: 0xb2,
        });
    }

    /// Apply the enabling branch of complete rev0 ROM `phy_rx_11b_opt`.
    pub fn enable_11b_optimization(&mut self, agc: &mut Agc<P>) {
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        agc.modify_rx_11b_path_control_0(|w| {
            w.set_bits_16_21_opaque(U32::constant::<0x3f>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        agc.modify_rx_11b_path_control_0(|w| {
            w.set_bits_8_13_opaque(U32::constant::<0x21>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        agc.modify_rx_11b_path_control_1(|w| {
            w.set_bits_10_15_opaque(U32::constant::<0x21>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        agc.modify_rx_11b_path_control_1(|w| {
            w.set_bits_0_3_opaque(U32::constant::<0x3>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        self.division.modify_rx_11b_mode_control(|w| {
            w.set_bits_12_15_opaque(U32::constant::<0x9>());
        });
        // SOURCE(esp32s31): ROM_REV0_PHY_AGC, S31_ESP_PACS_SVD.
        agc.modify_rx_11b_window_control(|w| {
            w.set_bits_0_8_opaque(U32::constant::<0x1c8>());
        });
    }
}
