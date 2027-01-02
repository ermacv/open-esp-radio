//! The crypto blocks' clocks: the word `CRYPTO_CTRL0`, whose fields are the
//! gates and the resets of every block of the group, the resets that hold
//! several of them, and the one source of their clock; and the 240 MHz
//! reference, one of its sources.
//!
//! No block writes the word: its owner switches it on and lends each block a view
//! of its own gate and reset. [`CryptoClocks`] is the group, off, with all that it
//! runs on: the reference and the share of it. [`CryptoClocks::on`] takes the source,
//! which is chosen once, and gives [`CryptoClocksOn`], a guard that borrows the group
//! and whose destructor switches it off: another source is another guard.
//!
//! ```compile_fail,E0499
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{CryptoClocks, CryptoSource};
//! fn again(clocks: &mut CryptoClocks) {
//!     // The clocks that are on are not switched on again.
//!     let on = clocks.on(CryptoSource::Reference240);
//!     let _again = clocks.on(CryptoSource::Crystal);
//!     drop(on);
//! }
//! ```
//!
//! [`CryptoClocksOn::lend`] gives [`AesClock`], [`EccClock`] and [`ShaClock`], one for each
//! driver. None has another's operations, and while one lives the group
//! is not switched off:
//!
//! ```compile_fail,E0505
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CryptoClocksOn;
//! fn down(mut clocks: CryptoClocksOn<'_>) {
//!     let lent = clocks.lend();
//!     drop(clocks);
//!     lent.aes.close();
//! }
//! ```
//!
//! They are up at once in one context, as each writes the one word by a
//! read-modify-write: a view goes to no other task, level or hart.
//!
//! ```compile_fail,E0277
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::EccClock;
//! fn movable<T: Send>() {}
//! movable::<EccClock<'static>>();
//! ```
//!
//! ECC's own code pulses its reset where that ends a calculation. It takes the line of
//! ECC's instance ([`EccClock::reset_line`]):
//!
//! ```
//! # use oer_ip_espressif_ecc_block::registers::resets;
//! # use oer_portable_machine_mmio::{At, ResetBy};
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::EccLine;
//! # use oer_soc_espressif_esp32s31_pac::instances::{Ecc, HpSysClkrst};
//! fn held<L, P: ResetBy<resets::Block, L>>() {}
//! held::<EccLine<'static, At<HpSysClkrst>>, At<Ecc>>();
//! ```
//!
//! and AES's is refused:
//!
//! ```compile_fail,E0271
//! # use oer_ip_espressif_ecc_block::registers::resets;
//! # use oer_portable_machine_mmio::{At, ResetBy};
//! # use oer_soc_espressif_esp32s31_pac::{hp_sys_clkrst::CryptoClockAes, instances::{Ecc, HpSysClkrst}};
//! fn held<L, P: ResetBy<resets::Block, L>>() {}
//! held::<CryptoClockAes<'static, At<HpSysClkrst>>, At<Ecc>>();
//! ```

use oer_portable_machine_mmio::{At, Placement};

use crate::shares::{Share, holder, node};
/// The line of AES's gate and reset, lent with [`AesClock`].
pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::CryptoClockAes as AesLine;
/// The line of ECC's gate and reset, lent with [`EccClock`].
pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::CryptoClockEcc as EccLine;
/// The line of SHA's gate and reset, lent with [`ShaClock`].
pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::CryptoClockSha as ShaLine;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::{CryptoClock, Reference240 as Reference240Word, crypto_ctrl0, ref_240m_ctrl0},
    instances,
};

#[cfg(test)]
mod tests;

/// The 240 MHz reference. It comes from the BBPLL.
///
/// Its one holder is the group of the crypto clocks, which opens its gate when it is
/// their source and shuts it at its end. It is open behind a reset, for nobody.
///
/// SOURCE: HW_S31_REFERENCES_SHUT_ALONE_20261231 (nothing else that a program has runs from it).
/// The vendor's revisions differ: in ESP-IDF 4d59230d a cold start shuts the gate where the harts
/// do not run from it (`esp_clk_tree.c`, `esp_clk_tree_initialize`), and in v6.1 the same line is
/// commented out.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Reference240<P: Placement = At<instances::HpSysClkrst>> {
    word: Reference240Word<P>,
}

impl<P: Placement> Reference240<P> {
    /// The device over its part.
    pub const fn new(word: Reference240Word<P>) -> Self {
        Self { word }
    }
}

/// What the crypto blocks run on.
///
/// A name a source that a stand has measured
/// (`ip/espressif/ecc/facts/sources.toml`, `HW718_S31_ECC_20261222`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CryptoSource {
    /// The crystal, 40 MHz.
    Crystal,
    /// The 240 MHz reference.
    Reference240,
}

/// The words of the crypto blocks' clocks and of the reference, which nobody has a share of
/// the clock tree for yet.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CryptoClockWords<P: Placement = At<instances::HpSysClkrst>> {
    word: CryptoClock<P>,
    reference: Reference240<P>,
}

impl<P: Placement> CryptoClockWords<P> {
    /// The words over their parts.
    pub const fn new(word: CryptoClock<P>, reference: Reference240<P>) -> Self {
        Self { word, reference }
    }

    /// The group, off, with its `share` of the reference.
    pub const fn sharing(
        self,
        share: Share<node::Reference240, holder::Crypto>,
    ) -> CryptoClocks<P> {
        CryptoClocks { words: self, share }
    }
}

/// The crypto blocks' clocks, off.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct CryptoClocks<P: Placement = At<instances::HpSysClkrst>> {
    words: CryptoClockWords<P>,
    /// The right to run from the reference: who changes it takes the group first.
    share: Share<node::Reference240, holder::Crypto>,
}

/// The crypto blocks' clocks, on from one source. Its destructor switches them off.
#[must_use = "the clocks go off with their guard"]
pub struct CryptoClocksOn<'c, P: Placement = At<instances::HpSysClkrst>> {
    group: &'c mut CryptoClocks<P>,
    source: CryptoSource,
}

impl<P: Placement> CryptoClocks<P> {
    /// The words and the share again: the group is off, as its last guard left it.
    pub fn into_parts(
        self,
    ) -> (
        CryptoClockWords<P>,
        Share<node::Reference240, holder::Crypto>,
    ) {
        (self.words, self.share)
    }

    /// The group's word, as it lies.
    pub fn read(&self) -> crypto_ctrl0::R {
        self.words.word.read_crypto_ctrl0()
    }

    /// The reference's word, as it lies.
    pub fn read_reference(&self) -> ref_240m_ctrl0::R {
        self.words.reference.word.read_ref_240m_ctrl0()
    }

    /// Switch the group's clocks on from `source`: the reference's gate when
    /// it is the source, the functional and the bus clock's common gates, then
    /// the source, each in a store of its own; and release the resets that
    /// hold several blocks: the group's, which holds all, DS's, which holds
    /// AES and SHA, ECDSA's, which holds ECC and SHA, and HMAC's, which holds SHA.
    ///
    /// **A departure.** The vendor releases them with each block's own reset:
    /// the group's and DS's at each AES key (`aes_ll_reset_register`,
    /// `aes_ll.h:49-57`), the group's and ECDSA's at each ECC reset
    /// (`ecc_ll_reset_register`, `ecc_ll.h:50-58`), all four at each of SHA's
    /// (`sha_ll_reset_register`). They are the group's and no
    /// block's, and nobody asserts them, so its owner releases them once.
    /// Shown by the four cases of `cargo hil run aes`.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_ECC_CLOCKS`
    /// (`esp_crypto_common_clk_enable`, `esp_crypto_periph_clk_enable`) and
    /// `TRM_S31_V02_CRYPTO_CLOCKS`.
    pub fn on(&mut self, source: CryptoSource) -> CryptoClocksOn<'_, P> {
        let CryptoClockWords { word, reference } = &mut self.words;
        let code = match source {
            CryptoSource::Crystal => crypto_ctrl0::RegCryptoClkSrcSel::Xtal,
            CryptoSource::Reference240 => {
                reference.word.modify_ref_240m_ctrl0(|w| {
                    w.set_reg_ref_240m_clk_en(ClockGate::Enabled);
                });
                crypto_ctrl0::RegCryptoClkSrcSel::PllF240m
            }
        };
        word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_sys_clk_en(ClockGate::Enabled);
        });
        word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_sec_clk_en(ClockGate::Enabled);
        });
        word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_clk_src_sel(code);
        });
        word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_rst_en(Reset::Released);
            w.set_reg_crypto_ds_rst_en(Reset::Released);
            w.set_reg_crypto_hmac_rst_en(Reset::Released);
            w.set_reg_crypto_ecdsa_rst_en(Reset::Released);
        });
        CryptoClocksOn {
            group: self,
            source,
        }
    }
}

impl<P: Placement> CryptoClocksOn<'_, P> {
    /// Lend AES, ECC and SHA their gates and resets.
    pub fn lend(&mut self) -> CryptoViews<'_, P> {
        let views = self.group.words.word.lend();
        CryptoViews {
            aes: AesClock(views.aes),
            ecc: EccClock {
                view: views.ecc,
                source: self.source,
            },
            sha: ShaClock(views.sha),
        }
    }
}

impl<P: Placement> Drop for CryptoClocksOn<'_, P> {
    /// Switch the group's clocks off: the source back to the crystal, then the
    /// common gates, and last the reference's gate, where it was the source.
    ///
    /// SOURCE: as [`CryptoClocks::on`], its other branch; [`Reference240`] for its gate.
    fn drop(&mut self) {
        let CryptoClockWords { word, reference } = &mut self.group.words;
        word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_clk_src_sel(crypto_ctrl0::RegCryptoClkSrcSel::Xtal);
        });
        word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_sys_clk_en(ClockGate::Disabled);
        });
        word.modify_crypto_ctrl0(|w| {
            w.set_reg_crypto_sec_clk_en(ClockGate::Disabled);
        });
        match self.source {
            CryptoSource::Crystal => {}
            CryptoSource::Reference240 => reference.word.modify_ref_240m_ctrl0(|w| {
                w.set_reg_ref_240m_clk_en(ClockGate::Disabled);
            }),
        }
    }
}

/// The views of the crypto clocks that are on, one a driver.
pub struct CryptoViews<'a, P: Placement = At<instances::HpSysClkrst>> {
    pub aes: AesClock<'a, P>,
    pub ecc: EccClock<'a, P>,
    pub sha: ShaClock<'a, P>,
}

/// AES's gate and reset, on the crypto clocks that are on.
pub struct AesClock<'a, P: Placement = At<instances::HpSysClkrst>>(AesLine<'a, P>);

impl<'a, P: Placement> AesClock<'a, P> {
    /// The line that holds AES in its reset, for the block's driver.
    pub const fn reset_line(&self) -> &AesLine<'a, P> {
        &self.0
    }

    /// Open AES's gate and run it from its reset, set and released.
    ///
    /// The driver does so at each key. The reset erases the output words,
    /// which are read-only by the manual, and it is the way out of a block
    /// that stuck.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_AES`
    /// (`aes_ll_enable_bus_clock`, `aes_ll_reset_register`), but the parents'
    /// resets, which [`CryptoClocks::on`] releases.
    pub fn run_from_reset(&self) {
        self.0.set_block_clock(ClockGate::Enabled);
        self.reset();
    }

    /// AES's reset set and released, its gate open.
    pub fn reset(&self) {
        self.0.set_block_reset(Reset::Asserted);
        self.0.set_block_reset(Reset::Released);
    }

    /// Close AES's gate.
    pub fn close(&self) {
        self.0.set_block_clock(ClockGate::Disabled);
    }
}

/// ECC's gate and reset, on the crypto clocks that are on.
pub struct EccClock<'a, P: Placement = At<instances::HpSysClkrst>> {
    view: EccLine<'a, P>,
    source: CryptoSource,
}

impl<'a, P: Placement> EccClock<'a, P> {
    /// The line that holds ECC in its reset, for the block's own code.
    pub const fn reset_line(&self) -> &EccLine<'a, P> {
        &self.view
    }

    /// What the block runs on: its calculations' times stand on it.
    pub const fn source(&self) -> CryptoSource {
        self.source
    }

    /// Open ECC's gate and run it from its reset, set and released. Its
    /// memories' power is not in this word.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_ECC_CLOCKS`
    /// (`_ecc_ll_enable_bus_clock`, `ecc_ll_reset_register`), but the parents'
    /// resets, which [`CryptoClocks::on`] releases.
    pub fn run_from_reset(&self) {
        self.view.set_block_clock(ClockGate::Enabled);
        self.reset();
    }

    /// ECC's reset set and released, its gate open: the one way to end a
    /// calculation that runs (`ip/espressif/ecc/facts/sources.toml`,
    /// `HW718_S31_ECC_20261222`). It leaves the memories as they are.
    pub fn reset(&self) {
        self.view.set_block_reset(Reset::Asserted);
        self.view.set_block_reset(Reset::Released);
    }

    /// Close ECC's gate.
    pub fn close(&self) {
        self.view.set_block_clock(ClockGate::Disabled);
    }
}

/// SHA's gate and reset, on the crypto clocks that are on.
pub struct ShaClock<'a, P: Placement = At<instances::HpSysClkrst>>(ShaLine<'a, P>);

impl<'a, P: Placement> ShaClock<'a, P> {
    /// The line that holds SHA in its reset, for the block's driver.
    pub const fn reset_line(&self) -> &ShaLine<'a, P> {
        &self.0
    }

    /// Open SHA's gate and run it from its reset, set and released.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_SHA`
    /// (`_sha_ll_enable_bus_clock`, `sha_ll_reset_register`), but the parents'
    /// resets, which [`CryptoClocks::on`] releases.
    pub fn run_from_reset(&self) {
        self.0.set_block_clock(ClockGate::Enabled);
        self.reset();
    }

    /// SHA's reset set and released, its gate open.
    pub fn reset(&self) {
        self.0.set_block_reset(Reset::Asserted);
        self.0.set_block_reset(Reset::Released);
    }

    /// Close SHA's gate.
    pub fn close(&self) {
        self.0.set_block_clock(ClockGate::Disabled);
    }
}
