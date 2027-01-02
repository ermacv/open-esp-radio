//! The words around the accelerator as they lie, and the source one command
//! runs from.

use oer_hil_services_ecc_facts::{Clocks, Level, Reference, Source};
use oer_soc_espressif_esp32s31_hal::peripherals::crypto_clocks::{
    ClockGate, CryptoClocks, CryptoSource, Reset,
};
use oer_soc_espressif_esp32s31_hal::peripherals::ecc::{EccMemLpEn, EccMemories, EccSurroundings};

/// The words as they lie.
pub(crate) fn read(
    group: &CryptoClocks,
    around: &EccSurroundings,
    memories: &EccMemories,
) -> Clocks {
    let word = group.read();
    let divider = around.divider.read_dpa_ctrl0();
    let reference = group.read_reference();
    let memory = memories.read();
    Clocks {
        open: [
            matches!(word.reg_crypto_sys_clk_en(), ClockGate::Enabled),
            matches!(word.reg_crypto_sec_clk_en(), ClockGate::Enabled),
            matches!(word.reg_crypto_aes_clk_en(), ClockGate::Enabled),
            matches!(word.reg_crypto_ds_clk_en(), ClockGate::Enabled),
            matches!(word.reg_crypto_ecc_clk_en(), ClockGate::Enabled),
            matches!(word.reg_crypto_ecdsa_clk_en(), ClockGate::Enabled),
        ],
        reset: [
            matches!(word.reg_crypto_rst_en(), Reset::Asserted),
            matches!(word.reg_crypto_sec_rst_en(), Reset::Asserted),
            matches!(word.reg_crypto_aes_rst_en(), Reset::Asserted),
            matches!(word.reg_crypto_ds_rst_en(), Reset::Asserted),
            matches!(word.reg_crypto_ecc_rst_en(), Reset::Asserted),
            matches!(word.reg_crypto_ecdsa_rst_en(), Reset::Asserted),
        ],
        source: word.reg_crypto_clk_src_sel().bits().get().to_le_bytes()[0],
        level: Level {
            level: divider.reg_sec_dpa_level().get().to_le_bytes()[0],
            selected: divider.reg_sec_dpa_cfg_sel(),
        },
        reference: Reference {
            open: matches!(reference.reg_ref_240m_clk_en(), ClockGate::Enabled),
            divider: reference.reg_ref_240m_clk_div_num(),
        },
        memory_mode: memory.ecc_mem_lp_mode().get().to_le_bytes()[0],
        memory_off_and_forced: [
            memory.ecc_mem_lp_en() == EccMemLpEn::Off,
            memory.ecc_mem_lp_force_ctrl(),
        ],
    }
}

/// The driver's name of a command's source.
pub(crate) const fn source(source: Source) -> CryptoSource {
    match source {
        Source::Crystal => CryptoSource::Crystal,
        Source::Reference240 => CryptoSource::Reference240,
    }
}
