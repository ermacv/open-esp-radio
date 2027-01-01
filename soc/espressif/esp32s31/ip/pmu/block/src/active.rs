//! The PMU's active state, which holds awake and to which a wake returns: its
//! clock power (`PMU.HP_ACTIVE_HP_CK_POWER`), one word that holds the PLLs' power
//! (the CPLL's and the MPLL's, the MPLL being PSRAM's clock) beside the radio front
//! end's; and its system clock, system control and bias (`PMU.HP_ACTIVE_SYSCLK`,
//! `HP_ACTIVE_HP_SYS_CNTL`, `HP_ACTIVE_BIAS`). The regulators of the same state are
//! [`CoreSupply`](crate::CoreSupply)'s.
//!
//! The four words are a part of their own (`PmuActiveCkPower`), and this module is
//! the one place that names their accessors. Their owner has one of two stages,
//! each giving its own fields and nothing else:
//!
//! - [`Plls`]: the bootstrap's (the HAL's `Root::into_bootstrap`), and a program's while its radio
//!   is at rest (the HAL's `RunningClocks::harts`), which
//!   sets the state's three words, keeps the PLLs it runs on powered and puts the
//!   radio's bit at rest;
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
use oer_soc_espressif_esp32s31_pac::{
    dictionaries::WatchdogPause,
    instances,
    pmu::{
        PmuActiveCkPower,
        dictionaries::{CpuStall, PadHold, PowerDown},
        hp_active_sysclk::HpActiveDigSysClkSel,
    },
};

#[cfg(test)]
mod tests;

/// The bootstrap's stage: the state's three words and the PLLs' power.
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

/// The power fields of the CPLL, the BBPLL and the MPLL, as the word holds them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct PllPower {
    /// The CPLL's power.
    cpll: Power,
    /// The CPLL's analog-I2C interface's power.
    cpll_i2c: Power,
    /// The BBPLL's power.
    bbpll: Power,
    /// The BBPLL's analog-I2C interface's power.
    bbpll_i2c: Power,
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

    /// Clear the baseband's analog-I²C power; every other bit of the word as read.
    fn set_baseband_i2c_off(&mut self) {
        self.part.modify_hp_active_hp_ck_power(|w| {
            w.clear_hp_active_xpd_bb_i2c();
        });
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
            bbpll: Power::from(word.hp_active_xpd_bbpll()),
            bbpll_i2c: Power::from(word.hp_active_xpd_bbpll_i2c()),
            mpll: Power::from(word.hp_active_xpd_mpll()),
            mpll_i2c: Power::from(word.hp_active_xpd_mpll_i2c()),
        }
    }

    /// Write the six PLL power fields in one read-modify-write; every other
    /// bit of the word keeps the value read.
    fn set_pll_power(&mut self, power: PllPower) {
        self.part.modify_hp_active_hp_ck_power(|w| {
            w.assign_hp_active_xpd_cpll(power.cpll.on())
                .assign_hp_active_xpd_cpll_i2c(power.cpll_i2c.on())
                .assign_hp_active_xpd_bbpll(power.bbpll.on())
                .assign_hp_active_xpd_bbpll_i2c(power.bbpll_i2c.on())
                .assign_hp_active_xpd_mpll(power.mpll.on())
                .assign_hp_active_xpd_mpll_i2c(power.mpll_i2c.on());
        });
    }
}

impl<P: Placement> ActivePower<Plls, P> {
    /// Set the active state's system clock, system control and bias as the vendor's
    /// `pmu_init` does, each word whole with one store, in its order: the clock's gate
    /// open, the C channel on, the bias powered, and every other field zero.
    ///
    /// Written whatever stands there: a reset of the core keeps the PMU's words.
    /// Awake, the clock's gate already reads open in `CLK_STATE0` with this word at
    /// its reset, so that field counts at a wake. What the C channel is no header
    /// says. The words lie before the modem gates' two immediate updates, which the
    /// bootstrap's end makes ([`RadioSupply::rest`](crate::RadioSupply::rest)), as in `pmu_init`.
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_ACTIVE_STATE; HW_S31_WARM_RESETS_PMU_20261128
    /// (the PMU's words are kept).
    pub fn set_state(&mut self) {
        self.part.modify_hp_active_sysclk(|w| {
            w.clear_hp_active_dig_sys_clk_no_div()
                .set_hp_active_icg_sys_clock_en()
                .clear_hp_active_sys_clk_slp_sel()
                .clear_hp_active_icg_slp_sel()
                .set_hp_active_dig_sys_clk_sel(HpActiveDigSysClkSel::Xtal);
        });
        self.part.modify_hp_active_hp_sys_cntl(|w| {
            w.set_hp_active_c_channel()
                .clear_hp_active_uart_wakeup_en()
                .set_hp_active_lp_pad_hold_all(PadHold::Released)
                .set_hp_active_hp_pad_hold_all(PadHold::Released)
                .clear_hp_active_dig_pad_slp_sel()
                .set_hp_active_dig_pause_wdt(WatchdogPause::Running)
                .set_hp_active_dig_cpu_stall(CpuStall::Running);
        });
        self.part.modify_hp_active_bias(|w| {
            w.set_hp_active_xpd_bias()
                .set_hp_active_dbg_atten(U32::constant::<0>())
                .set_hp_active_pd_cur(PowerDown::Powered)
                .clear_sleep();
        });
    }

    /// Put the radio's one power bit of the word, the baseband's analog I²C, at its
    /// power-on value, off: what a reset kept of the program before
    /// (`HW_S31_WARM_RESETS_PMU_20261128`). The PLLs' power stands. Switching it on is
    /// the radio's stage's alone.
    pub fn rest_baseband_i2c(&mut self) {
        self.set_baseband_i2c_off();
    }

    /// Keep the CPU PLL and its analog-I²C interface powered in the active
    /// state, which the PMU applies again on every state change.
    pub fn keep_cpu_pll(&mut self) {
        self.set_pll_power(PllPower {
            cpll: Power::On,
            cpll_i2c: Power::On,
            ..self.pll_power()
        });
    }

    /// Leave the CPU PLL and its analog-I²C interface without power in the active state: a wake
    /// does not bring them back.
    ///
    /// SOURCE: as [`BootPower::untie_cpu_pll`](crate::BootPower::untie_cpu_pll).
    pub fn release_cpu_pll(&mut self) {
        self.set_pll_power(PllPower {
            cpll: Power::Off,
            cpll_i2c: Power::Off,
            ..self.pll_power()
        });
    }

    /// Whether the active state gives the CPU PLL and its analog-I²C interface power, for a
    /// diagnostic record.
    pub fn keeps_cpu_pll(&self) -> [bool; 2] {
        let power = self.pll_power();
        [power.cpll.on(), power.cpll_i2c.on()]
    }

    /// Keep the BBPLL and its analog-I²C interface powered in the active state. The
    /// PMU applies the word at a wake; awake the ties hold the PLL
    /// ([`BootPower::tie_baseband_pll`](crate::BootPower::tie_baseband_pll)).
    ///
    /// SOURCE: ESP_IDF_B30AD8BA_S31_BBPLL_ENABLE.
    pub fn keep_baseband_pll(&mut self) {
        self.set_pll_power(PllPower {
            bbpll: Power::On,
            bbpll_i2c: Power::On,
            ..self.pll_power()
        });
    }

    /// Leave the BBPLL and its analog-I²C interface without power in the active state: a wake
    /// does not bring them back.
    ///
    /// SOURCE: as [`BootPower::untie_baseband_pll`](crate::BootPower::untie_baseband_pll).
    pub fn release_baseband_pll(&mut self) {
        self.set_pll_power(PllPower {
            bbpll: Power::Off,
            bbpll_i2c: Power::Off,
            ..self.pll_power()
        });
    }

    /// Whether the active state gives the BBPLL and its analog-I²C interface power, for a
    /// diagnostic record.
    pub fn keeps_baseband_pll(&self) -> [bool; 2] {
        let power = self.pll_power();
        [power.bbpll.on(), power.bbpll_i2c.on()]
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

    /// Leave the memory PLL and its analog-I²C interface without power in the active state: a wake
    /// does not bring them back.
    ///
    /// SOURCE: as [`BootPower::untie_memory_pll`](crate::BootPower::untie_memory_pll).
    pub fn release_memory_pll(&mut self) {
        self.set_pll_power(PllPower {
            mpll: Power::Off,
            mpll_i2c: Power::Off,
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
        self.set_baseband_i2c_off();
    }

    /// Whether the baseband's analog-I²C power is on. Writes nothing.
    pub fn frontend_baseband_i2c_powered(&self) -> bool {
        self.part
            .read_hp_active_hp_ck_power()
            .hp_active_xpd_bb_i2c()
    }
}
