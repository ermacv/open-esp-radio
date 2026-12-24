#![no_std]
#![forbid(unsafe_code)]

//! The boot clock words of `HP_SYS_CLKRST`, the keeper of the chip's clock
//! tree: one device, [`BootClocks`], over the PAC's `HpSysClkrstBootClock`
//! partition, and its atoms. An atom is one register sequence without a
//! decision; which value to write, and when, is its caller's.
//!
//! Its users:
//!
//! - the CPU clock: the root, the dividers, the update and the CPU PLL's
//!   calibration;
//! - the caches: their clocks held open;
//! - the flash: its clock word;
//! - the PSRAM: its controller's clocks and reset, the memory PLL's
//!   references and calibration.
//!
//! A second device, [`CalibrationClock`], holds the word that selects the
//! clock timer group zero's frequency counter counts; its user is the slow
//! clock's measurement.
//!
//! Two more, [`TimerGroup0Clock`] and [`TimerGroup1Clock`], hold the timer
//! groups' clock and reset words; their user is the watchdogs' driver.
//!
//! One, [`BusMonitorClock`], holds the bus monitor's gate; its user is the runtime's start.
//!
//! And two for the crypto blocks (`crypto`): [`CryptoClocks`], the word of
//! every crypto block's gate and reset, and [`Reference240`], a source of their
//! clock.
//!
//! And [`VoltageMonitorClock`], the voltage monitor's clocks.
//!
//! The root clock has no off: the device is handed over running, and its
//! owner compares and writes, never resets it.

#[cfg(test)]
extern crate std;

use oer_portable_machine_mmio::{At, CommandBusy, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::{
    hp_sys_clkrst::{
        HpSysClkrstBootClock, ref_500m_ctrl0::RegRef500mSel, soc_clk_sel::RegSocClkSel,
    },
    instances,
};

/// The clock and reset block's place in the chip: its instance's base.
pub type Placed = At<instances::HpSysClkrst>;

mod bus_monitor;
mod calibration;
mod crypto;
#[cfg(test)]
mod tests;
mod timer_group;
mod voltage_monitor;

pub use bus_monitor::BusMonitorClock;
pub use calibration::{CalibrationClock, RcSlowSelected};
pub use crypto::{
    AesClock, CryptoClocks, CryptoClocksOn, CryptoSource, CryptoViews, EccClock, Reference240,
};
/// A clock gate's two states, as [`FlashClock`] holds its three.
pub use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;
/// A reset's two states, as [`BootClocks::reset_psram_controller`] takes them.
pub use oer_soc_espressif_esp32s31_pac::dictionaries::Reset;
pub use timer_group::{TimerGroup0Clock, TimerGroup1Clock, TimerGroup1Running};
pub use voltage_monitor::VoltageMonitorClock;

/// The CPU's root clocks (`SOC_CLK_SEL`).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:613-632`
/// (`clk_ll_cpu_set_src`: 0 XTAL, 1 CPLL, 2 RC_FAST, 3 PLL_F240M).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuRoot {
    Xtal,
    Cpll,
    RcFast,
    PllF240m,
}

impl CpuRoot {
    const fn code(self) -> RegSocClkSel {
        match self {
            Self::Xtal => RegSocClkSel::Xtal,
            Self::Cpll => RegSocClkSel::Cpll,
            Self::RcFast => RegSocClkSel::RcFast,
            Self::PllF240m => RegSocClkSel::PllF240m,
        }
    }

    const fn from_code(code: RegSocClkSel) -> Self {
        match code {
            RegSocClkSel::Xtal => Self::Xtal,
            RegSocClkSel::Cpll => Self::Cpll,
            RegSocClkSel::RcFast => Self::RcFast,
            RegSocClkSel::PllF240m => Self::PllF240m,
        }
    }
}

/// How the memory clock divides the CPU clock (`MEM_CLK_DIV_NUM`, one bit).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MemDivider {
    /// The memory clock is the CPU clock.
    #[default]
    Same,
    /// The memory clock is half the CPU clock.
    Half,
}

/// The integer divider of every branch the CPU root feeds: each branch
/// divides its source by its code plus one, with the fractional parts zero.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:664-762`
/// (CPU from the root, memory/system from CPU, APB from system; divider
/// fields hold the integer divisor minus one).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BusDividers {
    pub cpu: u8,
    pub mem: MemDivider,
    pub sys: u8,
    pub apb: u8,
}

/// The CPU clock as the power-on reset leaves it: the crystal undivided.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/rtc_clk.c:159-182,535-540`
/// (`rtc_clk_cpu_freq_to_xtal` with `to_default`: "back to power-on reset
/// configuration (40 - 20 - 40/3 - 40/6)").
pub const RESET_ROOT: CpuRoot = CpuRoot::Xtal;

/// The dividers as the power-on reset leaves them: the memory clock half
/// the CPU clock, the system clock a third and the APB clock half the
/// system clock (40, 20, 13.3 and 6.7 MHz from the crystal).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/rtc_clk.c:159-182,535-540`
/// (dividers 1, 2, 3 and 2, through `rtc_clk_cpu_set_to_default_config`).
pub const RESET_DIVIDERS: BusDividers = BusDividers {
    cpu: 0,
    mem: MemDivider::Half,
    sys: 2,
    apb: 1,
};

/// The CPU's divider as it reads: its integer code and whether a
/// fractional part is set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpuDivider {
    /// The integer divisor minus one.
    pub integer: u8,
    /// Whether the fractional divider's numerator is nonzero.
    pub fractional: bool,
}

/// The flash clock word's fields (`FLASH_CTRL0`): its three gates, its
/// source and its divider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashClock {
    /// `FLASH_SYS_CLK_EN`.
    pub system: ClockGate,
    /// `FLASH_PLL_CLK_EN`.
    pub pll: ClockGate,
    /// `FLASH_CORE_CLK_EN`.
    pub core: ClockGate,
    /// `FLASH_CLK_SRC_SEL`.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:256-265`
    /// (0 XTAL, 1 BBPLL, 2 CPLL).
    pub source: U32<2>,
    /// `FLASH_CORE_CLK_DIV_NUM`: the divisor minus one.
    pub divider: u8,
}

/// The PSRAM controller's clock source code of the memory PLL.
///
/// SOURCE: ESP-IDF 4d80c1b2 `psram_ctrlr_ll.h:414-433`: source 1 is MPLL.
const PSRAM_MEMORY_PLL_SOURCE: U32<2> = U32::constant::<1>();

/// The flash controller's two resets (`FLASH_CTRL0`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashControllerResets {
    pub axi: ResetLine,
    pub apb: ResetLine,
}

/// One reset: its state, and whether it is held out of reset
/// (`FORCE_NORST`), which a reset then does not reach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResetLine {
    pub state: Reset,
    pub held_out: bool,
}

/// The boot clock words of `HP_SYS_CLKRST`.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BootClocks<P: Placement = Placed> {
    part: HpSysClkrstBootClock<P>,
}

impl<P: Placement> BootClocks<P> {
    /// The device over its partition.
    pub const fn new(part: HpSysClkrstBootClock<P>) -> Self {
        Self { part }
    }

    /// The live root (`SOC_CLK_SEL`).
    pub fn root(&self) -> CpuRoot {
        CpuRoot::from_code(self.part.read_soc_clk_sel().reg_soc_clk_sel())
    }

    /// The dividers as they read now: the CPU's, the memory's, the
    /// system's and the APB's, in that order.
    pub fn dividers(&self) -> BusDividers {
        let clocks = &self.part;
        BusDividers {
            cpu: clocks.read_cpu_freq_ctrl0().reg_cpu_clk_div_num(),
            mem: if clocks.read_mem_freq_ctrl0().reg_mem_clk_div_num() {
                MemDivider::Half
            } else {
                MemDivider::Same
            },
            sys: clocks.read_sys_freq_ctrl0().reg_sys_clk_div_num(),
            apb: clocks.read_apb_freq_ctrl0().reg_apb_clk_div_num(),
        }
    }

    /// The CPU's divider (`CPU_FREQ_CTRL0`), one read.
    pub fn cpu_divider(&self) -> CpuDivider {
        let word = self.part.read_cpu_freq_ctrl0();
        CpuDivider {
            integer: word.reg_cpu_clk_div_num(),
            fractional: word.reg_cpu_clk_div_numerator().get() != 0,
        }
    }

    /// Write every divider with its fractional parts zero, then the root:
    /// staged, applied only by the next [`start_update`](Self::start_update).
    pub fn stage(&mut self, root: CpuRoot, dividers: BusDividers) {
        let clocks = &mut self.part;
        let zero = U32::constant::<0>();
        clocks.modify_cpu_freq_ctrl0(|w| {
            w.set_reg_cpu_clk_div_num(dividers.cpu)
                .set_reg_cpu_clk_div_numerator(zero)
                .set_reg_cpu_clk_div_denominator(zero);
        });
        clocks.modify_mem_freq_ctrl0(|w| {
            w.assign_reg_mem_clk_div_num(dividers.mem == MemDivider::Half);
        });
        clocks.modify_sys_freq_ctrl0(|w| {
            w.set_reg_sys_clk_div_num(dividers.sys)
                .set_reg_sys_clk_div_numerator(zero)
                .set_reg_sys_clk_div_denominator(zero);
        });
        clocks.modify_apb_freq_ctrl0(|w| {
            w.set_reg_apb_clk_div_num(dividers.apb)
                .set_reg_apb_clk_div_numerator(zero)
                .set_reg_apb_clk_div_denominator(zero);
        });
        clocks.modify_soc_clk_sel(|w| {
            w.set_reg_soc_clk_sel(root.code());
        });
    }

    /// Start the SOC clock update (`ROOT_CLK_CTRL0.SOC_CLK_UPDATE`), which
    /// latches the staged root and every divider at once and clears when
    /// done; refused, writing nothing, while one runs.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:602-606`.
    ///
    /// # Errors
    /// [`CommandBusy`] while an update runs.
    pub fn start_update(&mut self) -> Result<(), CommandBusy> {
        self.part.start_root_clk_ctrl0_reg_soc_clk_update()
    }

    /// Whether the update still runs.
    pub fn update_pending(&self) -> bool {
        self.part.root_clk_ctrl0_reg_soc_clk_update_busy()
    }

    /// Let the CPU PLL's calibration run: `CPU_PLL_CAL_STOP` cleared.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2 `clk_tree_ll.h:458-479` (calibration started
    /// by clearing `CPU_PLL_CAL_STOP`, ended when `CPU_PLL_CAL_END` reads 1,
    /// stopped by setting `CPU_PLL_CAL_STOP`).
    pub fn start_cpll_calibration(&mut self) {
        self.part.modify_ana_pll_ctrl0(|w| {
            w.clear_reg_cpu_pll_cal_stop();
        });
    }

    /// Whether the CPU PLL's calibration has ended (`CPU_PLL_CAL_END`).
    pub fn cpll_calibrated(&self) -> bool {
        self.part.read_ana_pll_ctrl0().reg_cpu_pll_cal_end()
    }

    /// Stop the CPU PLL's calibration: `CPU_PLL_CAL_STOP` set.
    pub fn stop_cpll_calibration(&mut self) {
        self.part.modify_ana_pll_ctrl0(|w| {
            w.set_reg_cpu_pll_cal_stop();
        });
    }

    /// Let the memory PLL's calibration run: `MSPI_CAL_STOP` cleared.
    ///
    /// SOURCE: ESP-IDF b30ad8ba
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:503-517`.
    pub fn start_memory_pll_calibration(&mut self) {
        self.part.modify_ana_pll_ctrl0(|w| {
            w.clear_reg_mspi_cal_stop();
        });
    }

    /// Stop the memory PLL's calibration: `MSPI_CAL_STOP` set.
    pub fn stop_memory_pll_calibration(&mut self) {
        self.part.modify_ana_pll_ctrl0(|w| {
            w.set_reg_mspi_cal_stop();
        });
    }

    /// Whether the memory PLL's calibration has ended (`MSPI_CAL_END`).
    ///
    /// SOURCE: ESP-IDF b30ad8ba
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:519-527`
    /// (`clk_ll_mpll_calibration_is_done`).
    pub fn memory_pll_calibrated(&self) -> bool {
        self.part.read_ana_pll_ctrl0().reg_mspi_cal_end()
    }

    /// Hold the clocks of the CPU's and the ROM's path to the caches open
    /// (`REG_*_CLK_FORCE_ON`), so that none closes by itself while the caches
    /// rest; the word's gates and resets stay as they are.
    ///
    /// SOURCE: ESP_IDF_4D80C1B2_S31_CACHE_CLK_INIT.
    pub fn hold_cache_clocks(&mut self) {
        self.part.modify_cache_ctrl0(|w| {
            w.set_reg_cpu_acache_cpu_clk_force_on()
                .set_reg_rom_acache_mem_clk_force_on()
                .set_reg_cpu_cache_cpu_clk_force_on()
                .set_reg_mspi_cache_sys_clk_force_on();
        });
    }

    /// The flash clock word's fields, one read.
    pub fn flash_clock(&self) -> FlashClock {
        let word = self.part.read_flash_ctrl0();
        FlashClock {
            system: word.reg_flash_sys_clk_en(),
            pll: word.reg_flash_pll_clk_en(),
            core: word.reg_flash_core_clk_en(),
            source: word.reg_flash_clk_src_sel(),
            divider: word.reg_flash_core_clk_div_num(),
        }
    }

    /// Write the flash clock word's fields in one read-modify-write; every
    /// other bit keeps the value read.
    pub fn set_flash_clock(&mut self, clock: FlashClock) {
        self.part.modify_flash_ctrl0(|w| {
            w.set_reg_flash_sys_clk_en(clock.system)
                .set_reg_flash_pll_clk_en(clock.pll)
                .set_reg_flash_core_clk_en(clock.core)
                .set_reg_flash_clk_src_sel(clock.source)
                .set_reg_flash_core_clk_div_num(clock.divider);
        });
    }

    /// Open the PSRAM controller's bus clock (`PSRAM_SYS_CLK_EN`).
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/esp32s31.rs:173-187`,
    /// `esp-hal/src/soc/esp32s31/clocks.rs:746-768` (the controller's gates
    /// and reset).
    pub fn open_psram_bus_clock(&mut self) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_sys_clk_en(ClockGate::Enabled);
        });
    }

    /// Put both of the PSRAM controller's resets (AXI and APB) in `reset`.
    pub fn reset_psram_controller(&mut self, reset: Reset) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_axi_rst_en(reset)
                .set_reg_psram_apb_rst_en(reset);
        });
    }

    /// The flash controller's resets as they read now.
    pub fn flash_controller_resets(&self) -> FlashControllerResets {
        let word = self.part.read_flash_ctrl0();
        FlashControllerResets {
            axi: ResetLine {
                state: word.reg_flash_axi_rst_en(),
                held_out: word.reg_flash_axi_force_norst(),
            },
            apb: ResetLine {
                state: word.reg_flash_apb_rst_en(),
                held_out: word.reg_flash_apb_force_norst(),
            },
        }
    }

    /// Put both of the flash controller's resets (AXI and APB) in `reset`,
    /// as the PSRAM's pair. The vendor never resets the flash's controller
    /// after the ROM; the pair's use is a stand run's
    /// (HW_S31_FLASH_RESET_WORDS_20261221).
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/soc/esp32s31/register/soc/hp_sys_clkrst_reg.h:981-1005`
    /// (`FLASH_CTRL0`'s `REG_FLASH_AXI_RST_EN`, `REG_FLASH_APB_RST_EN`);
    /// the PSRAM's pair in
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:393-399`.
    pub fn reset_flash_controller(&mut self, reset: Reset) {
        self.part.modify_flash_ctrl0(|w| {
            w.set_reg_flash_axi_rst_en(reset)
                .set_reg_flash_apb_rst_en(reset);
        });
    }

    /// Feed the PSRAM controller from the memory PLL.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:414-433`.
    pub fn select_psram_memory_pll(&mut self) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_clk_src_sel(PSRAM_MEMORY_PLL_SOURCE);
        });
    }

    /// Open the PSRAM controller's function clocks (`PSRAM_PLL_CLK_EN`,
    /// `PSRAM_CORE_CLK_EN`).
    pub fn open_psram_function_clock(&mut self) {
        self.part.modify_psram_ctrl0(|w| {
            w.set_reg_psram_pll_clk_en(ClockGate::Enabled)
                .set_reg_psram_core_clk_en(ClockGate::Enabled);
        });
    }

    /// The memory PLL's references: the 25-MHz and 50-MHz dividers, then
    /// the 500-MHz reference from the memory PLL.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`
    /// (the 500-MHz reference from MPLL).
    pub fn set_memory_pll_references(&mut self, dividers: ReferenceDividers) {
        self.part.modify_ref_25m_ctrl0(|w| {
            w.set_reg_ref_25m_clk_div_num(dividers.reference_25m.0);
        });
        self.part.modify_ref_50m_ctrl0(|w| {
            w.set_reg_ref_50m_clk_div_num(dividers.reference_50m.0);
        });
        self.part.modify_ref_500m_ctrl0(|w| {
            w.set_reg_ref_500m_sel(RegRef500mSel::Mpll);
        });
    }
}

/// A divider of one of the memory PLL's references: the code of its field
/// (`REF_25M_CTRL0.REG_REF_25M_CLK_DIV_NUM`, `REF_50M_CTRL0.
/// REG_REF_50M_CLK_DIV_NUM`), the divisor minus one. Every code of the
/// field's eight bits is one: the model names no narrower range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReferenceDivider(u8);

impl ReferenceDivider {
    /// The divider whose field code is `code` (the divisor minus one).
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        Self(code)
    }
}

/// The dividers of the memory PLL's 25-MHz and 50-MHz references.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReferenceDividers {
    /// The 25-MHz reference's divider.
    pub reference_25m: ReferenceDivider,
    /// The 50-MHz reference's divider.
    pub reference_50m: ReferenceDivider,
}
