//! The crypto blocks' clocks: the word `CRYPTO_CTRL0`, whose fields are the
//! gates and the resets of every block of the group, the resets that hold
//! several of them, and the one source of their clock; and the 240 MHz
//! reference, one of its sources.
//!
//! No block writes the word: its owner gives each an operation, and does in it
//! what that block needs of the rest of the word. [`CryptoClocks`] is the group
//! as the split gives it. [`CryptoClocks::set_up`] takes the source, which is
//! chosen once: [`CryptoClocksOn`] has no operation that selects another, and
//! [`CryptoClocksOn::take_down`] gives the group back.
//!
//! ```compile_fail,E0599
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{CryptoClocksOn, CryptoSource};
//! fn again(clocks: CryptoClocksOn) {
//!     // The clocks that are on are not set up again.
//!     clocks.set_up(CryptoSource::Crystal);
//! }
//! ```
//!
//! The AES driver holds [`AesClock`], AES's operations alone, which gives the
//! clocks back at its end:
//!
//! ```compile_fail,E0599
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::AesClock;
//! fn others(clock: AesClock) {
//!     // AES's holder takes nothing of the group down.
//!     clock.take_down();
//! }
//! ```

use oer_portable_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::{CryptoClock, Reference240 as Reference240Word, crypto_ctrl0, ref_240m_ctrl0},
    instances,
};

#[cfg(test)]
mod tests;

/// The 240 MHz reference. It comes from the BBPLL.
///
/// Its one holder today is the crypto clocks, which hold it as long as they
/// are on. Holding it opens its gate; letting it go leaves the gate open, as
/// the reset does: when to close what idles is the application's to say, and
/// no image says it.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_gate_ll.h:379-385`.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Reference240<P: Placement = At<instances::HpSysClkrst>> {
    word: Reference240Word<P>,
}

impl<P: Placement> Reference240<P> {
    /// The device over its part.
    pub const fn new(word: Reference240Word<P>) -> Self {
        Self { word }
    }

    /// Its word, as it lies.
    pub fn read(&self) -> ref_240m_ctrl0::R {
        self.word.read_ref_240m_ctrl0()
    }
}

/// What the crypto blocks run on.
///
/// A variant a source that a stand has measured
/// (`ip/espressif/ecc/facts/sources.toml`, `HW718_S31_ECC_20261222`).
pub enum CryptoSource<P: Placement = At<instances::HpSysClkrst>> {
    /// The crystal, 40 MHz.
    Crystal,
    /// The 240 MHz reference, held while the clocks are on.
    Reference240(Reference240<P>),
}

/// The crypto blocks' clocks before their set-up.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CryptoClocks<P: Placement = At<instances::HpSysClkrst>> {
    word: CryptoClock<P>,
}

/// The crypto blocks' clocks, on from one source.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CryptoClocksOn<P: Placement = At<instances::HpSysClkrst>> {
    word: CryptoClock<P>,
    source: CryptoSource<P>,
}

impl<P: Placement> CryptoClocks<P> {
    /// The device over its part.
    pub const fn new(word: CryptoClock<P>) -> Self {
        Self { word }
    }

    /// The word, as it lies.
    pub fn read(&self) -> crypto_ctrl0::R {
        self.word.read_crypto_ctrl0()
    }

    /// Switch the group's clocks on from `source`: the reference's gate when
    /// it is the source, the functional and the bus clock's common gates, then
    /// the source, each in a store of its own.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_ECC_CLOCKS`
    /// (`esp_crypto_common_clk_enable`, `esp_crypto_periph_clk_enable`) and
    /// `TRM_S31_V02_CRYPTO_CLOCKS`.
    pub fn set_up(mut self, mut source: CryptoSource<P>) -> CryptoClocksOn<P> {
        let code = match &mut source {
            CryptoSource::Crystal => crypto_ctrl0::RegCryptoClkSrcSel::Xtal,
            CryptoSource::Reference240(reference) => {
                reference.word.modify_ref_240m_ctrl0(|w| {
                    w.set_reg_ref_240m_clk_en();
                });
                crypto_ctrl0::RegCryptoClkSrcSel::PllF240m
            }
        };
        self.word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_sys_clk_en();
        });
        self.word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_sec_clk_en();
        });
        self.word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_clk_src_sel(code);
        });
        CryptoClocksOn {
            word: self.word,
            source,
        }
    }
}

impl<P: Placement> CryptoClocksOn<P> {
    /// Switch the group's clocks off: the source back to the crystal, then the
    /// common gates. The group and its source come back.
    ///
    /// SOURCE: as [`CryptoClocks::set_up`], its other branch.
    pub fn take_down(mut self) -> (CryptoClocks<P>, CryptoSource<P>) {
        self.word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_clk_src_sel(crypto_ctrl0::RegCryptoClkSrcSel::Xtal);
        });
        self.word.modify_crypto_ctrl0(|w| {
            w.clear_reg_crypto_sys_clk_en();
        });
        self.word.modify_crypto_ctrl0(|w| {
            w.clear_reg_crypto_sec_clk_en();
        });
        (CryptoClocks { word: self.word }, self.source)
    }

    /// AES's part of the clocks, for its driver to hold.
    pub const fn into_aes(self) -> AesClock<P> {
        AesClock { clocks: self }
    }

    /// Open ECC's gate and run it from its reset: the gate; its reset set and
    /// released; the group's released, then ECDSA's, which holds ECC as well.
    /// Its memories' power is not in this word.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_ECC_CLOCKS`
    /// (`_ecc_ll_enable_bus_clock`, `ecc_ll_reset_register`).
    pub fn run_ecc_from_reset(&mut self) {
        self.word.set_ecc_block_clock(ClockGate::Enabled);
        self.word.set_ecc_block_reset(Reset::Asserted);
        self.word.set_ecc_block_reset(Reset::Released);
        self.word.modify_crypto_ctrl0(|w| {
            w.clear_reg_crypto_rst_en();
        });
        self.word.modify_crypto_ctrl0(|w| {
            w.clear_reg_crypto_ecdsa_rst_en();
        });
    }
}

/// AES's gate and reset, on the crypto clocks that are on.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AesClock<P: Placement = At<instances::HpSysClkrst>> {
    clocks: CryptoClocksOn<P>,
}

impl<P: Placement> AesClock<P> {
    /// Open AES's gate and run it from its reset: the gate; its reset set and
    /// released; the group's and DS's released in one store, as either holds
    /// AES in reset.
    ///
    /// The driver does so at each key. The reset erases the output words,
    /// which are read-only by the manual, and it is the way out of a block
    /// that stuck.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_AES`
    /// (`aes_ll_enable_bus_clock`, `aes_ll_reset_register`).
    pub fn run_from_reset(&mut self) {
        self.clocks.word.set_aes_block_clock(ClockGate::Enabled);
        self.reset();
        self.clocks.word.modify_crypto_ctrl0(|w| {
            w.clear_reg_crypto_rst_en();
            w.clear_reg_crypto_ds_rst_en();
        });
    }

    /// AES's reset set and released, its gate open.
    pub fn reset(&mut self) {
        self.clocks.word.set_aes_block_reset(Reset::Asserted);
        self.clocks.word.set_aes_block_reset(Reset::Released);
    }

    /// Close AES's gate.
    pub fn close(&mut self) {
        self.clocks.word.set_aes_block_clock(ClockGate::Disabled);
    }

    /// The clocks whole again.
    pub fn into_clocks(self) -> CryptoClocksOn<P> {
        self.clocks
    }
}
