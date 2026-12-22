//! The words around the accelerator: read as they lie, and the four writes
//! this probe makes to them. The crypto word lies with the AES owner and is
//! lent for a call.

use oer_hil_services_ecc_facts::{Clocks, Level, Reference, Source};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{EccMemories, EccSurroundings};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::{CryptoClock, crypto_ctrl0::RegCryptoClkSrcSel},
};

/// The words as they lie.
pub(crate) fn read(word: &CryptoClock, around: &EccSurroundings, memories: &EccMemories) -> Clocks {
    let word = word.read_crypto_ctrl0();
    let divider = around.divider.read_dpa_ctrl0();
    let reference = around.reference.read_ref_240m_ctrl0();
    let memory = memories.read();
    Clocks {
        open: [
            word.reg_crypto_sys_clk_en(),
            word.reg_crypto_sec_clk_en(),
            matches!(word.reg_crypto_aes_clk_en(), ClockGate::Enabled),
            word.reg_crypto_ds_clk_en(),
            matches!(word.reg_crypto_ecc_clk_en(), ClockGate::Enabled),
            word.reg_crypto_ecdsa_clk_en(),
        ],
        reset: [
            word.reg_crypto_rst_en(),
            word.reg_crypto_sec_rst_en(),
            matches!(word.reg_crypto_aes_rst_en(), Reset::Asserted),
            word.reg_crypto_ds_rst_en(),
            matches!(word.reg_crypto_ecc_rst_en(), Reset::Asserted),
            word.reg_crypto_ecdsa_rst_en(),
        ],
        source: word.reg_crypto_clk_src_sel().bits().get().to_le_bytes()[0],
        level: Level {
            level: divider.reg_sec_dpa_level().get().to_le_bytes()[0],
            selected: divider.reg_sec_dpa_cfg_sel(),
        },
        reference: Reference {
            open: reference.reg_ref_240m_clk_en(),
            divider: reference.reg_ref_240m_clk_div_num(),
        },
        memory_mode: memory.ecc_mem_lp_mode().get().to_le_bytes()[0],
        memory_off_and_forced: [memory.ecc_mem_lp_en(), memory.ecc_mem_lp_force_ctrl()],
    }
}

/// Switch the accelerator on, in the vendor's order: the 240 MHz reference
/// and the common gates, the block's gate, its memories' power, its reset
/// set and released, the group's and ECDSA's released. The reference comes
/// from the BBPLL, which the USB console's clock comes from too: it is
/// switched on here and by nobody off.
///
/// SOURCE: ESP_IDF_4D80C1B2_S31_ECC_CLOCKS, `esp_crypto_ecc_enable_periph_clk`.
pub(crate) fn switch_on(
    word: &mut CryptoClock,
    around: &mut EccSurroundings,
    memories: &mut EccMemories,
) {
    around.reference.modify_ref_240m_ctrl0(|w| {
        w.set_reg_ref_240m_clk_en();
    });
    word.modify_crypto_ctrl0(|w| {
        w.set_reg_crypto_sys_clk_en();
    });
    word.modify_crypto_ctrl0(|w| {
        w.set_reg_crypto_sec_clk_en();
    });
    word.modify_crypto_ctrl0(|w| {
        w.set_reg_crypto_ecc_clk_en(ClockGate::Enabled);
    });
    memories.power_up();
    reset(word);
}

/// The block's reset set and released, and what else holds it released.
pub(crate) fn reset(word: &mut CryptoClock) {
    word.modify_crypto_ctrl0(|w| {
        w.set_reg_crypto_ecc_rst_en(Reset::Asserted);
    });
    word.modify_crypto_ctrl0(|w| {
        w.set_reg_crypto_ecc_rst_en(Reset::Released);
    });
    word.modify_crypto_ctrl0(|w| {
        w.clear_reg_crypto_rst_en();
    });
    word.modify_crypto_ctrl0(|w| {
        w.clear_reg_crypto_ecdsa_rst_en();
    });
}

/// Select the clock of every crypto block. No block calculates meanwhile.
pub(crate) fn select(word: &mut CryptoClock, source: Source) {
    word.modify_crypto_ctrl0(|w| {
        w.set_reg_crypto_clk_src_sel(match source {
            Source::Crystal => RegCryptoClkSrcSel::Xtal,
            Source::Reference240 => RegCryptoClkSrcSel::PllF240m,
        });
    });
}
