//! The PMU's active-state clock power (`PMU.HP_ACTIVE_HP_CK_POWER`): one
//! word that holds the PLLs' power (the CPLL's and the MPLL's, the MPLL
//! being PSRAM's clock) beside the radio front end's.
//!
//! The word is a part of its own (`PmuActiveCkPower`), and this module is
//! the one place that names its accessor. Its owner has one of two stages,
//! each giving its own fields and nothing else:
//!
//! - [`Plls`]: the bootstrap's (the HAL's `Root::into_bootstrap`), which
//!   keeps the PLLs it runs on powered;
//! - [`Radio`]: the radio domain's (the HAL's `Root::into_runtime`), which
//!   powers the front end and its baseband's analog I²C.
//!
//! So the radio cannot change the PLLs' power: its stage has no operation
//! that reaches their fields.
//!
//! ```compile_fail,E0599
//! use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, Radio};
//! fn keep(power: &mut ActivePower<Radio>) {
//!     power.keep_memory_pll();
//! }
//! ```
//!
//! SOURCE: ESP-IDF 4d80c1b2 `components/soc/esp32s31/register/soc/pmu_reg.h`
//! (`HP_ACTIVE_HP_CK_POWER`: CPLL and MPLL power and their analog-I2C power).

use core::marker::PhantomData;

use oer_portable_machine_mmio::{At, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{instances, pmu::PmuActiveCkPower};

#[cfg(test)]
mod tests;

/// The bootstrap's stage: the PLLs' power.
#[derive(Debug)]
pub enum Plls {}

/// The radio domain's stage: the front end's power.
#[derive(Debug)]
pub enum Radio {}

/// One power field of the active state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Power {
    #[default]
    Off,
    On,
}

impl From<bool> for Power {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

impl Power {
    const fn on(self) -> bool {
        matches!(self, Self::On)
    }
}

/// The CPLL and MPLL power fields, as the word holds them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct PllPower {
    /// The CPLL's power.
    cpll: Power,
    /// The CPLL's analog-I2C interface's power.
    cpll_i2c: Power,
    /// The MPLL's power.
    mpll: Power,
    /// The MPLL's analog-I2C interface's power.
    mpll_i2c: Power,
}

/// The owner of the active-state clock power in stage `S`.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ActivePower<S, P: Placement = At<instances::Pmu>> {
    part: PmuActiveCkPower<P>,
    _stage: PhantomData<fn() -> S>,
}

impl<S, P: Placement> ActivePower<S, P> {
    /// Own the word for stage `S`.
    pub const fn new(part: PmuActiveCkPower<P>) -> Self {
        Self {
            part,
            _stage: PhantomData,
        }
    }

    /// The word as the hardware has it, for a diagnostic record. Writes
    /// nothing.
    pub fn record_word(&self) -> u32 {
        self.part.read_hp_active_hp_ck_power().record_word()
    }
}

#[cfg(test)]
impl<'a, S> ActivePower<S, oer_portable_machine_mmio::Host<'a>> {
    /// The owner over host memory from the PMU's base.
    pub(crate) fn host(
        words: &'a mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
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
            cpll: Power::from(word.hp_active_xpd_cpll()),
            cpll_i2c: Power::from(word.hp_active_xpd_cpll_i2c()),
            mpll: Power::from(word.hp_active_xpd_mpll()),
            mpll_i2c: Power::from(word.hp_active_xpd_mpll_i2c()),
        }
    }

    /// Write the four PLL power fields in one read-modify-write; every other
    /// bit of the word keeps the value read.
    fn set_pll_power(&mut self, power: PllPower) {
        self.part.modify_hp_active_hp_ck_power(|w| {
            w.assign_hp_active_xpd_cpll(power.cpll.on())
                .assign_hp_active_xpd_cpll_i2c(power.cpll_i2c.on())
                .assign_hp_active_xpd_mpll(power.mpll.on())
                .assign_hp_active_xpd_mpll_i2c(power.mpll_i2c.on());
        });
    }
}

impl<P: Placement> ActivePower<Plls, P> {
    /// Keep the CPU PLL and its analog-I²C interface powered in the active
    /// state, which the PMU applies again on every state change.
    pub fn keep_cpu_pll(&mut self) {
        self.set_pll_power(PllPower {
            cpll: Power::On,
            cpll_i2c: Power::On,
            ..self.pll_power()
        });
    }

    /// Keep the memory PLL and its analog-I²C interface powered in the
    /// active state.
    pub fn keep_memory_pll(&mut self) {
        self.set_pll_power(PllPower {
            mpll: Power::On,
            mpll_i2c: Power::On,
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
    pub fn enable_frontend_baseband_power(&mut self) {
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
    pub fn disable_frontend_baseband_i2c_power(&mut self) {
        self.part.modify_hp_active_hp_ck_power(|w| {
            w.clear_hp_active_xpd_bb_i2c();
        });
    }

    /// Whether the baseband's analog-I²C power is on. Writes nothing.
    pub fn frontend_baseband_i2c_powered(&self) -> bool {
        self.part
            .read_hp_active_hp_ck_power()
            .hp_active_xpd_bb_i2c()
    }
}
