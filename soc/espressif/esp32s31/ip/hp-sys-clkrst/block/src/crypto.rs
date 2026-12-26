//! The crypto blocks' clocks: the word `CRYPTO_CTRL0`, whose fields are the
//! gates and the resets of every block of the group, the resets that hold
//! several of them, and the one source of their clock; and the 240 MHz
//! reference, one of its sources.
//!
//! No block writes the word: its owner sets it up and lends each block a view
//! of its own gate and reset. [`CryptoClocks`] is the group as the split gives
//! it. [`CryptoClocks::set_up`] takes the source, which is chosen once:
//! [`CryptoClocksOn`] has no operation that selects another, and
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
//! [`CryptoClocksOn::lend`] gives [`AesClock`] and [`EccClock`], one for each
//! driver. Neither has the other's operations, and while one lives the group
//! is not taken down:
//!
//! ```compile_fail,E0505
//! # use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CryptoClocksOn;
//! fn down(mut clocks: CryptoClocksOn) {
//!     let lent = clocks.lend();
//!     clocks.take_down();
//!     lent.aes.close();
//! }
//! ```
//!
//! Both are up at once in one context, as each writes the one word by a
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
/// The line of ECC's gate and reset, lent with [`EccClock`].
pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::CryptoClockEcc as EccLine;
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    hp_sys_clkrst::{
        CryptoClock, CryptoClockAes, Reference240 as Reference240Word, crypto_ctrl0, ref_240m_ctrl0,
    },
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
    /// the source, each in a store of its own; and release the resets that
    /// hold several blocks: the group's, which holds all, DS's, which holds
    /// AES, and ECDSA's, which holds ECC.
    ///
    /// **A departure.** The vendor releases them with each block's own reset:
    /// the group's and DS's at each AES key (`aes_ll_reset_register`,
    /// `aes_ll.h:49-57`), the group's and ECDSA's at each ECC reset
    /// (`ecc_ll_reset_register`, `ecc_ll.h:50-58`). They are the group's and no
    /// block's, and nobody asserts them, so its owner releases them once.
    /// Shown by the four cases of `cargo hil run aes`.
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
        self.word.modify_crypto_ctrl0(|w| {
            w.clear_reg_crypto_rst_en();
            w.clear_reg_crypto_ds_rst_en();
            w.clear_reg_crypto_ecdsa_rst_en();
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

    /// Lend AES and ECC their gates and resets.
    pub fn lend(&mut self) -> CryptoViews<'_, P> {
        let views = self.word.lend();
        CryptoViews {
            aes: AesClock(views.aes),
            ecc: EccClock {
                view: views.ecc,
                source: &self.source,
            },
        }
    }
}

/// The views of the crypto clocks that are on, one a driver.
pub struct CryptoViews<'a, P: Placement = At<instances::HpSysClkrst>> {
    pub aes: AesClock<'a, P>,
    pub ecc: EccClock<'a, P>,
}

/// AES's gate and reset, on the crypto clocks that are on.
pub struct AesClock<'a, P: Placement = At<instances::HpSysClkrst>>(CryptoClockAes<'a, P>);

impl<P: Placement> AesClock<'_, P> {
    /// Open AES's gate and run it from its reset, set and released.
    ///
    /// The driver does so at each key. The reset erases the output words,
    /// which are read-only by the manual, and it is the way out of a block
    /// that stuck.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_AES`
    /// (`aes_ll_enable_bus_clock`, `aes_ll_reset_register`), but the parents'
    /// resets, which [`CryptoClocks::set_up`] releases.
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
    source: &'a CryptoSource<P>,
}

impl<'a, P: Placement> EccClock<'a, P> {
    /// The line that holds ECC in its reset, for the block's own code.
    pub const fn reset_line(&self) -> &EccLine<'a, P> {
        &self.view
    }

    /// What the block runs on: its calculations' times stand on it.
    pub const fn source(&self) -> &CryptoSource<P> {
        self.source
    }

    /// Open ECC's gate and run it from its reset, set and released. Its
    /// memories' power is not in this word.
    ///
    /// SOURCE: the model's `ESP_IDF_4D80C1B2_S31_ECC_CLOCKS`
    /// (`_ecc_ll_enable_bus_clock`, `ecc_ll_reset_register`), but the parents'
    /// resets, which [`CryptoClocks::set_up`] releases.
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
