//! The PMU's active-state clock power (`PMU.HP_ACTIVE_HP_CK_POWER`): one
//! word that holds the PLLs' power (the CPLL's and the MPLL's, the MPLL
//! being PSRAM's clock) beside the radio front end's.
//!
//! The word is a part of its own (`PmuActiveCkPower`), and this module is
//! the one place that names its accessor. Its owner has one of two stages,
//! each giving its own fields and nothing else:
//!
//! - [`Plls`]: the bootstrap's (`Root::into_bootstrap`), which keeps the
//!   PLLs it runs on powered;
//! - [`Radio`]: the radio domain's (`Root::into_runtime`), which powers the
//!   front end and its baseband's analog I²C.
//!
//! So the radio cannot change the PLLs' power: its stage has no operation
//! that reaches their fields.
//!
//! ```compile_fail,E0277
//! use oer_chips_esp32s31_hal::power::active_power::{ActivePower, Radio};
//! use oer_chips_family_boot::{Access, clock::ActivePllPower};
//! fn keep(power: &mut ActivePower<Radio>, access: Access<'_>) {
//!     power.keep_memory_pll(access);
//! }
//! ```
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/register/soc/pmu_reg.h`
//! (`HP_ACTIVE_HP_CK_POWER`: CPLL and MPLL power and their analog-I2C power).

use core::marker::PhantomData;

use oer_chips_esp32s31_pac::{instances, pmu::PmuActiveCkPower};
use oer_chips_family_boot::{Access, clock::ActivePllPower};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Fixed, Placement};

#[cfg(test)]
mod tests;

/// The bootstrap's stage: the PLLs' power.
#[derive(Debug)]
pub enum Plls {}

/// The radio domain's stage: the front end's power.
#[derive(Debug)]
pub enum Radio {}

/// The CPLL and MPLL power fields, as the word holds them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct PllPower {
    /// The CPLL is powered.
    cpll: bool,
    /// The CPLL's analog-I2C interface is powered.
    cpll_i2c: bool,
    /// The MPLL is powered.
    mpll: bool,
    /// The MPLL's analog-I2C interface is powered.
    mpll_i2c: bool,
}

/// The owner of the active-state clock power in stage `S`.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ActivePower<S, P: Placement = Fixed<{ instances::pmu::BASE }>> {
    part: PmuActiveCkPower<P>,
    _stage: PhantomData<fn() -> S>,
}

impl<S, P: Placement> ActivePower<S, P> {
    /// Own the word for stage `S`.
    pub(crate) const fn new(part: PmuActiveCkPower<P>) -> Self {
        Self {
            part,
            _stage: PhantomData,
        }
    }

    /// The word as the hardware has it, for a diagnostic record. Writes
    /// nothing.
    pub(crate) fn record_word(&self) -> u32 {
        self.part.read_hp_active_hp_ck_power().record_word()
    }
}

#[cfg(test)]
impl<'a, S> ActivePower<S, oer_portable_mmio::Host<'a>> {
    /// The owner over host memory from the PMU's base.
    pub(crate) fn host(words: &'a mut [u32]) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        PmuActiveCkPower::host(words).map(|part| Self {
            part,
            _stage: PhantomData,
        })
    }
}

impl<P: Placement> ActivePower<Plls, P> {
    /// The PLL power fields read now.
    fn pll_power(&self) -> PllPower {
        let word = self.part.read_hp_active_hp_ck_power();
        PllPower {
            cpll: word.hp_active_xpd_cpll(),
            cpll_i2c: word.hp_active_xpd_cpll_i2c(),
            mpll: word.hp_active_xpd_mpll(),
            mpll_i2c: word.hp_active_xpd_mpll_i2c(),
        }
    }

    /// Write the four PLL power fields in one read-modify-write; every other
    /// bit of the word keeps the value read.
    fn set_pll_power(&mut self, power: PllPower) {
        self.part.modify_hp_active_hp_ck_power(|w| {
            w.assign_hp_active_xpd_cpll(power.cpll)
                .assign_hp_active_xpd_cpll_i2c(power.cpll_i2c)
                .assign_hp_active_xpd_mpll(power.mpll)
                .assign_hp_active_xpd_mpll_i2c(power.mpll_i2c);
        });
    }
}

impl<P: Placement> ActivePllPower for ActivePower<Plls, P> {
    fn keep_cpu_pll(&mut self, _: Access<'_>) {
        self.set_pll_power(PllPower {
            cpll: true,
            cpll_i2c: true,
            ..self.pll_power()
        });
    }

    fn keep_memory_pll(&mut self, _: Access<'_>) {
        self.set_pll_power(PllPower {
            mpll: true,
            mpll_i2c: true,
            ..self.pll_power()
        });
    }
}

impl<P: Placement> ActivePower<Radio, P> {
    /// Power the front end and its baseband's analog I²C: the ROM's
    /// `phy_open_fe_bb_clk` store of bits 3:0 and 22, every other bit of
    /// the word as read.
    ///
    /// SOURCE: BLOB_ROM_S31_PMU_ACTIVE_CK_LOW4, S31_PMU_HEADERS.
    pub(crate) fn enable_frontend_baseband_power(&mut self) {
        self.part.modify_hp_active_hp_ck_power(|w| {
            // SOURCE: BLOB_ROM_S31_PMU_ACTIVE_CK_LOW4; observed configuration image.
            w.set_bits_0_3_opaque(U32::constant::<0xf>());
            w.set_hp_active_xpd_bb_i2c();
        });
    }

    /// Take the baseband's analog-I²C power down
    /// (`HP_ACTIVE_HP_CK_POWER.HP_ACTIVE_XPD_BB_I2C`, bit 22), the one field
    /// of [`Self::enable_frontend_baseband_power`] that holds power; every
    /// other bit of the word as read. The PHY's take-down's, among its own
    /// fields. Clear at power-on, set from the first registration on.
    ///
    /// SOURCE: S31_PMU_HEADERS; HW_S31_RADIO_POWER_ON_WORDS_20261128 (the
    /// word's power-on image `0x44000000`, the bit clear).
    pub(crate) fn disable_frontend_baseband_i2c_power(&mut self) {
        self.part.modify_hp_active_hp_ck_power(|w| {
            w.clear_hp_active_xpd_bb_i2c();
        });
    }

    /// Whether the baseband's analog-I²C power is on: a test's reading.
    #[cfg(test)]
    pub(crate) fn frontend_baseband_i2c_powered(&self) -> bool {
        self.part
            .read_hp_active_hp_ck_power()
            .hp_active_xpd_bb_i2c()
    }
}
