//! The clock owner: the CPU root and dividers, the CPU PLL and its power,
//! the clock update, the flash clock, the memory PLL and the PSRAM's supply.

mod lp_fast;
pub use lp_fast::{LpFastClock, LpFastSource};

use crate::peripherals::analog_bus::{Request, routed_field};
use oer_chips_family_boot::adoption::CpuHz;
use oer_chips_family_boot::{
    Access, Busy,
    analog::FieldBus,
    clock::{ClockUpdate, CpuClockRegisters, PllPower, PllRegisters},
    flash::FlashClockRegisters,
    psram::MemoryClockRegisters,
    wait::BoundedWait,
};
use oer_chips_family_registers_analog_i2c::FieldValue;
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;

use super::CpuProfile;
use oer_portable_mmio::{Fixed, Placement};

use oer_chips_esp32s31_pac::{
    dictionaries::ClockGate,
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::{HpSysClkrstBootClock, flash_ctrl0},
    instances,
    lp_aonclkrst::LpAonClkrstCpll,
    pmu::PmuBootClock,
};

/// The chip's supported crystal, in hertz: the clock owner's divider
/// calculation and the PHY's RFPLL read it.
/// SOURCE: ESP-IDF 4d80c1b2 `soc/esp32s31/include/soc/clk_tree_defs.h:125-127`.
pub const XTAL_HZ: u32 = 40_000_000;

/// The rates the CPU runs at on this chip, while the bootstrap runs and
/// after it:
///
/// - the crystal undivided: the ROM's rate after a power-on reset, on which
///   the bootstrap starts before the clock owner switches the CPU to its
///   profile;
/// - every [`CpuProfile`]'s rate: what the clock owner sets.
///
/// The CPU's two other roots (`SOC_CLK_SEL`) are not among them: the clock
/// owner admits neither for the CPU. RC_FAST's rate is not measured and the
/// PLL_F240M is not brought up by it, so no rate of theirs is known
/// (`CpuFrequency::from_dividers` refuses both). A new profile or root
/// moves [`SLOWEST_CPU`] and [`FASTEST_CPU`] or fails the build.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/bootloader_support/src/bootloader_clock_init.c:23-25` ("the
/// ROM bootloader is running at 40 MHz" on a power-on reset) and
/// [`XTAL_HZ`].
pub const CPU_RATES: [CpuHz; 1 + CpuProfile::ALL.len()] = const {
    let mut rates = [hertz(XTAL_HZ); 1 + CpuProfile::ALL.len()];
    let mut index = 0;
    while index < CpuProfile::ALL.len() {
        rates[index + 1] = hertz(CpuProfile::ALL[index].clock().rates.cpu_hz);
        index += 1;
    }
    rates
};

/// The slowest of [`CPU_RATES`].
pub const SLOWEST_CPU: CpuHz = const {
    let mut slowest = CPU_RATES[0];
    let mut index = 1;
    while index < CPU_RATES.len() {
        if CPU_RATES[index].get() < slowest.get() {
            slowest = CPU_RATES[index];
        }
        index += 1;
    }
    slowest
};

/// The fastest of [`CPU_RATES`].
pub const FASTEST_CPU: CpuHz = const {
    let mut fastest = CPU_RATES[0];
    let mut index = 1;
    while index < CPU_RATES.len() {
        if CPU_RATES[index].get() > fastest.get() {
            fastest = CPU_RATES[index];
        }
        index += 1;
    }
    fastest
};

/// A rate of [`CPU_RATES`]; zero fails the build.
const fn hertz(hz: u32) -> CpuHz {
    match CpuHz::new(hz) {
        Some(rate) => rate,
        None => panic!("a CPU rate is nonzero"),
    }
}

/// A stable CPU rate, derived from the owned clock registers, never ROM state.
#[cfg(any(target_arch = "riscv32", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CpuFrequency(u32);

#[cfg(any(target_arch = "riscv32", test))]
impl CpuFrequency {
    fn from_dividers(root: CpuRoot, cpu: u8, pll: CpllDividers) -> Option<Self> {
        let root_hz = match root {
            CpuRoot::Xtal => XTAL_HZ,
            CpuRoot::Cpll => XTAL_HZ
                .checked_mul(u32::from(pll.feedback))?
                .checked_div(pll.reference.get())?,
            // The bootstrap profiles use XTAL or the calibrated CPLL. No
            // guessed oscillator rate is admitted for a short settle.
            CpuRoot::RcFast | CpuRoot::PllF240m => return None,
        };
        let hz = root_hz / (u32::from(cpu) + 1);
        (hz != 0).then_some(Self(hz))
    }
}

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
    const fn code(self) -> oer_chips_esp32s31_pac::hp_sys_clkrst::soc_clk_sel::RegSocClkSel {
        use oer_chips_esp32s31_pac::hp_sys_clkrst::soc_clk_sel::RegSocClkSel;
        match self {
            Self::Xtal => RegSocClkSel::Xtal,
            Self::Cpll => RegSocClkSel::Cpll,
            Self::RcFast => RegSocClkSel::RcFast,
            Self::PllF240m => RegSocClkSel::PllF240m,
        }
    }
    const fn from_code(
        code: oer_chips_esp32s31_pac::hp_sys_clkrst::soc_clk_sel::RegSocClkSel,
    ) -> Self {
        use oer_chips_esp32s31_pac::hp_sys_clkrst::soc_clk_sel::RegSocClkSel;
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

/// The CPU PLL's divider pair (`LP_AONCLKRST_CPLL_DIV`): 320 MHz is the
/// 40 MHz XTAL times the feedback divider over the reference divider.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:410-453`
/// (feedback 8, reference 1 for 320 MHz) and
/// `components/soc/esp32s31/register/soc/lp_clkrst_reg.h` (`CPLL_DIV`: reset 15/2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpllDividers {
    pub feedback: u8,
    pub reference: U32<4>,
}

/// The CPU clock's root selection and dividers (`HP_SYS_CLKRST`) and the
/// CPU PLL's dividers (`LP_AON_CLKRST`).
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ClockRegisters<
    P: Placement = Fixed<{ instances::hp_sys_clkrst::BASE }>,
    Q: Placement = Fixed<{ instances::lp_aon_clkrst::BASE }>,
    R: Placement = Fixed<{ instances::pmu::BASE }>,
    S: Placement = Fixed<{ instances::hp_alive_sys::BASE }>,
> {
    hp_sys_clkrst: HpSysClkrstBootClock<P>,
    lp_aon_clkrst: LpAonClkrstCpll<Q>,
    pmu: PmuBootClock<R>,
    hp_alive_sys: HpAliveSysPllClock<S>,
}

/// Read-only adoption authority. Runtime receives no clock-programming port.
pub struct RuntimeCpuClock(ClockRegisters);

impl RuntimeCpuClock {
    pub(crate) fn new(clock: ClockRegisters) -> Self {
        Self(clock)
    }
}

impl oer_chips_family_boot::adoption::CpuClock for RuntimeCpuClock {
    fn sample(self) -> oer_chips_family_boot::adoption::CpuRate {
        #[cfg(target_arch = "riscv32")]
        {
            let cpu = self.0.hp_sys_clkrst.read_cpu_freq_ctrl0();
            let code = self.0.hp_sys_clkrst.read_soc_clk_sel().reg_soc_clk_sel();
            let pll = self.0.lp_aon_clkrst.read_cpll_div();
            cpu_rate(
                CpuRoot::from_code(code),
                cpu.reg_cpu_clk_div_num(),
                cpu.reg_cpu_clk_div_numerator().get() != 0,
                CpllDividers {
                    feedback: pll.cpll_fb_div(),
                    reference: pll.cpll_ref_div(),
                },
            )
        }
        // The host has no CPU clock to read: its adoption counts nothing.
        #[cfg(not(target_arch = "riscv32"))]
        {
            let _ = self.0;
            oer_chips_family_boot::adoption::CpuRate::Unsupported(
                oer_chips_family_boot::adoption::UnsupportedCpuClock::UnknownRate,
            )
        }
    }
}

/// The adopted CPU rate from the root, the integer divider, whether a
/// fractional divider is set, and the CPU PLL's dividers.
#[cfg(any(target_arch = "riscv32", test))]
fn cpu_rate(
    root: CpuRoot,
    divider: u8,
    fractional: bool,
    pll: CpllDividers,
) -> oer_chips_family_boot::adoption::CpuRate {
    use oer_chips_family_boot::adoption::{CpuHz, CpuRate, UnsupportedCpuClock};
    // The rate first: with a root of no known rate the divider says nothing.
    match (
        CpuFrequency::from_dividers(root, divider, pll).and_then(|rate| CpuHz::new(rate.0)),
        fractional,
    ) {
        (None, _) => CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate),
        (Some(_), true) => CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider),
        (Some(hz), false) => CpuRate::Integer(hz),
    }
}

impl ClockRegisters {
    /// Own the bootstrap's clock parts.
    pub(crate) fn new(
        hp_sys_clkrst: HpSysClkrstBootClock,
        lp_aon_clkrst: LpAonClkrstCpll,
        pmu: PmuBootClock,
        hp_alive_sys: HpAliveSysPllClock,
    ) -> Self {
        Self {
            hp_sys_clkrst,
            lp_aon_clkrst,
            pmu,
            hp_alive_sys,
        }
    }
}

/// The CPU clock as the power-on reset leaves it: the crystal undivided,
/// the memory clock half of it, the system clock a third and the APB clock
/// half the system clock (40, 20, 13.3 and 6.7 MHz).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/rtc_clk.c:159-182,535-540`
/// (`rtc_clk_cpu_freq_to_xtal` with `to_default`: "back to power-on reset
/// configuration (40 - 20 - 40/3 - 40/6)", dividers 1, 2, 3 and 2, through
/// `rtc_clk_cpu_set_to_default_config`).
impl<P: Placement, Q: Placement, R: Placement, S: Placement>
    oer_chips_family_boot::clock::ResetClock for ClockRegisters<P, Q, R, S>
{
    const RESET_ROOT: CpuRoot = CpuRoot::Xtal;
    const RESET_DIVIDERS: BusDividers = BusDividers {
        cpu: 0,
        mem: MemDivider::Half,
        sys: 2,
        apb: 1,
    };
}

impl<P: Placement, Q: Placement, R: Placement, S: Placement> CpuClockRegisters
    for ClockRegisters<P, Q, R, S>
{
    type Root = CpuRoot;
    type Dividers = BusDividers;

    fn root(&self, _: Access<'_>) -> Option<CpuRoot> {
        Some(CpuRoot::from_code(
            self.hp_sys_clkrst.read_soc_clk_sel().reg_soc_clk_sel(),
        ))
    }

    fn dividers(&self, _: Access<'_>) -> BusDividers {
        let clocks = &self.hp_sys_clkrst;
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

    fn stage(&mut self, _: Access<'_>, root: CpuRoot, dividers: BusDividers) {
        let clocks = &mut self.hp_sys_clkrst;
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
}

/// The CPU PLL's divider pair and calibration.
///
/// SOURCE: ESP-IDF 4d80c1b2 `clk_tree_ll.h:458-479` (calibration started by
/// clearing `CPU_PLL_CAL_STOP`, ended when `CPU_PLL_CAL_END` reads 1,
/// stopped by setting `CPU_PLL_CAL_STOP`).
impl<P: Placement, Q: Placement, R: Placement, S: Placement> PllRegisters
    for ClockRegisters<P, Q, R, S>
{
    type Target = CpllDividers;

    fn target(&self, _: Access<'_>) -> CpllDividers {
        let divider = self.lp_aon_clkrst.read_cpll_div();
        CpllDividers {
            feedback: divider.cpll_fb_div(),
            reference: divider.cpll_ref_div(),
        }
    }

    fn set_target(&mut self, _: Access<'_>, target: CpllDividers) {
        self.lp_aon_clkrst.modify_cpll_div(|w| {
            w.set_cpll_fb_div(target.feedback)
                .set_cpll_ref_div(target.reference);
        });
    }

    fn start_calibration(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_ana_pll_ctrl0(|w| {
            w.clear_reg_cpu_pll_cal_stop();
        });
    }

    fn calibration_done(&self, _: Access<'_>) -> bool {
        self.hp_sys_clkrst
            .read_ana_pll_ctrl0()
            .reg_cpu_pll_cal_end()
    }

    fn stop_calibration(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_ana_pll_ctrl0(|w| {
            w.set_reg_cpu_pll_cal_stop();
        });
    }
}

/// The SOC clock update (`ROOT_CLK_CTRL0.SOC_CLK_UPDATE`): it latches the
/// staged root and every divider at once, and clears when done.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:602-606`.
impl<P: Placement, Q: Placement, R: Placement, S: Placement> ClockUpdate
    for ClockRegisters<P, Q, R, S>
{
    fn start_update(&mut self, _: Access<'_>) -> Result<(), Busy> {
        self.hp_sys_clkrst
            .start_root_clk_ctrl0_reg_soc_clk_update()
            .map_err(|_| Busy)
    }

    fn update_pending(&self, _: Access<'_>) -> bool {
        self.hp_sys_clkrst.root_clk_ctrl0_reg_soc_clk_update_busy()
    }
}

/// A PLL's lane in the PMU's immediate tie fields (`IMM_HP_CK_POWER_1`):
/// each 4-bit tie field holds one bit per PLL.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/register/soc/pmu_reg.h:1964-2133` (the
/// per-PLL bits: CPLL the lowest, MPLL the highest of each field).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PllLane {
    Cpll,
    Mpll,
}

impl PllLane {
    const fn bit(self) -> U32<4> {
        match self {
            Self::Cpll => U32::constant::<0b0001>(),
            Self::Mpll => U32::constant::<0b1000>(),
        }
    }
}

/// The CPU PLL powered: its power and analog-I2C ties, its clock gate tie,
/// then its 300-MHz clock gate.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:93-99`
/// (`clk_ll_cpll_enable`; its active-state power belongs to the radio PMU
/// block's owner).
impl<P: Placement, Q: Placement, R: Placement, S: Placement> PllPower
    for ClockRegisters<P, Q, R, S>
{
    fn power_up(&mut self, _: Access<'_>) {
        let lane = PllLane::Cpll.bit();
        self.pmu.trigger_imm_hp_ck_power_1_tie_high_xpd_pll(lane);
        self.pmu
            .trigger_imm_hp_ck_power_1_tie_high_xpd_pll_i2c(lane);
        self.pmu
            .trigger_imm_hp_ck_power_1_tie_high_global_pll_icg(lane);
        self.hp_alive_sys.modify_hp_clk_ctrl(|w| {
            w.set_hp_cpll_300m_clk_en();
        });
    }
}

/// The flash clock as the take left it, restored after a failed sweep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashClockWord(flash_ctrl0::R);

/// The flash clock's three gates, source and divider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashClockSource {
    system: ClockGate,
    pll: ClockGate,
    core: ClockGate,
    source: U32<2>,
    divider: u8,
}

/// The crystal, the flash clock's source the take wants.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:256-265`
/// (`FLASH_CLK_SRC_SEL`: 0 XTAL, 1 BBPLL, 2 CPLL); stand read
/// `research/709-what-the-bootstrap-takes-over-2026-12-20.md` §PR 6 (the
/// ROM leaves 0 with divider 0 after a DIO/80-MHz header, all three
/// boards).
const FLASH_START_SOURCE: U32<2> = U32::constant::<0>();

/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-90`:
/// SPLL / 4, the 120 MHz flash tuning clock.
const FLASH_TUNING_SOURCE: U32<2> = U32::constant::<1>();
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-90`: divisor minus one.
const FLASH_TUNING_DIVIDER: u8 = 3;

/// The flash clock (`FLASH_CTRL0`): the sweep's rate is the 480-MHz SPLL
/// divided by four, 120 MHz, its gates open.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-90`
/// (`set_flash_clock_120mhz`: source 1, divider field 3).
///
/// The take's clock is the crystal undivided, 40 MHz, which depends on no
/// PLL: the ROM leaves it, and the vendor's loader leaves the CPLL / 4,
/// which the CPU clock's set-up calibrates again.
impl<P: Placement, Q: Placement, R: Placement, S: Placement> FlashClockRegisters
    for ClockRegisters<P, Q, R, S>
{
    type Start = FlashClockSource;
    const START: FlashClockSource = FlashClockSource {
        system: ClockGate::Enabled,
        pll: ClockGate::Enabled,
        core: ClockGate::Enabled,
        source: FLASH_START_SOURCE,
        divider: 0,
    };

    fn start_clock(&self, _: Access<'_>) -> FlashClockSource {
        let word = self.hp_sys_clkrst.read_flash_ctrl0();
        FlashClockSource {
            system: word.reg_flash_sys_clk_en(),
            pll: word.reg_flash_pll_clk_en(),
            core: word.reg_flash_core_clk_en(),
            source: word.reg_flash_clk_src_sel(),
            divider: word.reg_flash_core_clk_div_num(),
        }
    }

    fn set_start_clock(&mut self, _: Access<'_>, start: FlashClockSource) {
        self.hp_sys_clkrst.modify_flash_ctrl0(|w| {
            w.set_reg_flash_sys_clk_en(start.system)
                .set_reg_flash_pll_clk_en(start.pll)
                .set_reg_flash_core_clk_en(start.core)
                .set_reg_flash_clk_src_sel(start.source)
                .set_reg_flash_core_clk_div_num(start.divider);
        });
    }

    type Saved = FlashClockWord;

    fn save_clock(&self, _: Access<'_>) -> FlashClockWord {
        FlashClockWord(self.hp_sys_clkrst.read_flash_ctrl0())
    }

    fn select_tuning_clock(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_flash_ctrl0(|w| {
            w.set_reg_flash_sys_clk_en(oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled)
                .set_reg_flash_pll_clk_en(oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled)
                .set_reg_flash_core_clk_en(oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled)
                .set_reg_flash_clk_src_sel(FLASH_TUNING_SOURCE)
                .set_reg_flash_core_clk_div_num(FLASH_TUNING_DIVIDER);
        });
    }

    fn restore_clock(&mut self, _: Access<'_>, FlashClockWord(saved): FlashClockWord) {
        self.hp_sys_clkrst.modify_flash_ctrl0(|w| {
            w.set_reg_flash_sys_clk_en(saved.reg_flash_sys_clk_en())
                .set_reg_flash_pll_clk_en(saved.reg_flash_pll_clk_en())
                .set_reg_flash_core_clk_en(saved.reg_flash_core_clk_en())
                .set_reg_flash_clk_src_sel(saved.reg_flash_clk_src_sel())
                .set_reg_flash_core_clk_div_num(saved.reg_flash_core_clk_div_num());
        });
    }
}

/// A level of the PSRAM PHY's external LDO: its reference and multiplier
/// codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PsramSupplyLevel {
    pub dref: U32<4>,
    pub mul: U32<3>,
}

/// SOURCE: ESP-IDF 4d80c1b2 `psram_ctrlr_ll.h:414-433`: source 1 is MPLL.
const PSRAM_MEMORY_PLL_SOURCE: U32<2> = U32::constant::<1>();
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`.
const REFERENCE_25M_DIVIDER: u8 = 19;
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`.
const REFERENCE_50M_DIVIDER: u8 = 9;

/// The memory PLL (MPLL), the PSRAM PHY's supply and the PSRAM
/// controller's clocks and reset (`PSRAM_CTRL0`).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:414-433`
/// (the source code 1, MPLL) and
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:200-208`
/// (`clk_ll_mpll_enable`: the gate tie, the power ties, the 500-MHz gate);
/// esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351` (the
/// reference dividers 19 and 9, the 500-MHz reference from MPLL, the LDO's
/// fields) and `esp-hal/src/psram/esp32s31.rs:173-187`,
/// `esp-hal/src/soc/esp32s31/clocks.rs:746-768` (the controller's gates and
/// reset).
/// The memory PLL's `I2C_MPLL_IR_CAL_EXT_CAP`, 3, written before the PLL
/// is powered. Its meaning is not known: the vendor's loader writes it
/// without a comment, and the ROM leaves 1 (three boards read in the ROM's
/// download mode); kept until a stand run shows the PSRAM's clock without
/// it.
///
/// SOURCE: ESP-IDF 9a97f6c5
/// `components/bootloader_support/src/esp32s31/bootloader_esp32s31.c:61`
/// (`bootloader_hardware_init`, before the memory PLL is configured);
/// the read of 1: `HW_S31_MPLL_ROUTE_20261220`.
pub const MEMORY_PLL_IR_CAL_EXT_CAP: FieldValue<Request> = const {
    match routed_field(oer_chips_esp32s31_pac::analog_i2c::mpll::ir_cal_ext_cap::IR_CAL_EXT_CAP) {
        Some(field) => match field.place(3) {
            Some(value) => value,
            None => panic!("3 fits the field"),
        },
        None => panic!("a host serves the memory PLL's block"),
    }
};

impl<P: Placement, Q: Placement, R: Placement, S: Placement> MemoryClockRegisters
    for ClockRegisters<P, Q, R, S>
{
    type SupplyLevel = PsramSupplyLevel;
    type AnalogValue = FieldValue<Request>;

    fn set_memory_pll_analog<N, C>(
        &mut self,
        _: Access<'_>,
        bus: &mut N,
        wait: BoundedWait<'_, '_, C>,
    ) -> Result<(), N::Fault>
    where
        N: FieldBus<Value = FieldValue<Request>>,
        C: Clock + ?Sized,
    {
        bus.write_field(MEMORY_PLL_IR_CAL_EXT_CAP, wait)
    }

    fn open_controller_clock(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_psram_ctrl0(|w| {
            w.set_reg_psram_sys_clk_en(oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled);
        });
    }

    fn assert_controller_reset(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_psram_ctrl0(|w| {
            w.set_reg_psram_axi_rst_en(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted)
                .set_reg_psram_apb_rst_en(oer_chips_esp32s31_pac::dictionaries::Reset::Asserted);
        });
    }

    fn release_controller_reset(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_psram_ctrl0(|w| {
            w.set_reg_psram_axi_rst_en(oer_chips_esp32s31_pac::dictionaries::Reset::Released)
                .set_reg_psram_apb_rst_en(oer_chips_esp32s31_pac::dictionaries::Reset::Released);
        });
    }

    fn select_memory_pll(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_psram_ctrl0(|w| {
            w.set_reg_psram_clk_src_sel(PSRAM_MEMORY_PLL_SOURCE);
        });
    }

    fn limit_supply_current(&mut self, _: Access<'_>, limited: bool) {
        self.pmu.modify_ext_ldo_ctrl(|w| {
            w.assign_ext_cur_lim(limited);
        });
    }

    fn set_supply_level(&mut self, _: Access<'_>, level: PsramSupplyLevel) {
        self.pmu.modify_ext_ldo_ctrl(|w| {
            w.set_ext_ldo_mul(level.mul)
                .set_ext_ldo_dref(level.dref)
                .clear_ext_ldo_tie_high();
        });
    }

    fn enable_supply_detector(&mut self, _: Access<'_>) {
        self.pmu.modify_ext_ldo_ctrl(|w| {
            w.set_ext_ldo_en_vdet();
        });
    }

    fn power_supply(&mut self, _: Access<'_>) {
        self.pmu.modify_psram_cfg(|w| {
            w.set_psram_xpd();
        });
    }

    fn set_memory_pll_references(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_ref_25m_ctrl0(|w| {
            w.set_reg_ref_25m_clk_div_num(REFERENCE_25M_DIVIDER);
        });
        self.hp_sys_clkrst.modify_ref_50m_ctrl0(|w| {
            w.set_reg_ref_50m_clk_div_num(REFERENCE_50M_DIVIDER);
        });
        self.hp_sys_clkrst.modify_ref_500m_ctrl0(|w| {
            w.set_reg_ref_500m_sel(
                oer_chips_esp32s31_pac::hp_sys_clkrst::ref_500m_ctrl0::RegRef500mSel::Mpll,
            );
        });
    }

    fn power_memory_pll(&mut self, _: Access<'_>) {
        let lane = PllLane::Mpll.bit();
        self.pmu
            .trigger_imm_hp_ck_power_1_tie_high_global_pll_icg(lane);
        self.pmu.trigger_imm_hp_ck_power_1_tie_high_xpd_pll(lane);
        self.pmu
            .trigger_imm_hp_ck_power_1_tie_high_xpd_pll_i2c(lane);
        self.hp_alive_sys.modify_hp_clk_ctrl(|w| {
            w.set_hp_mpll_500m_clk_en();
        });
    }

    fn open_function_clock(&mut self, _: Access<'_>) {
        self.hp_sys_clkrst.modify_psram_ctrl0(|w| {
            w.set_reg_psram_pll_clk_en(oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled)
                .set_reg_psram_core_clk_en(
                    oer_chips_esp32s31_pac::dictionaries::ClockGate::Enabled,
                );
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, 'b, 'c, 'd>
    ClockRegisters<
        oer_portable_mmio::Host<'a>,
        oer_portable_mmio::Host<'b>,
        oer_portable_mmio::Host<'c>,
        oer_portable_mmio::Host<'d>,
    >
{
    /// The clock owner over host memory from each instance's base.
    pub fn host(
        hp_sys_clkrst: &'a mut [u32],
        lp_aon_clkrst: &'b mut [u32],
        pmu: &'c mut [u32],
        hp_alive_sys: &'d mut [u32],
    ) -> Result<Self, oer_portable_mmio::HostTooSmall> {
        Ok(Self {
            hp_sys_clkrst: HpSysClkrstBootClock::host(hp_sys_clkrst)?,
            lp_aon_clkrst: LpAonClkrstCpll::host(lp_aon_clkrst)?,
            pmu: PmuBootClock::host(pmu)?,
            hp_alive_sys: HpAliveSysPllClock::host(hp_alive_sys)?,
        })
    }
}

#[cfg(test)]
impl<P: Placement, Q: Placement, R: Placement, S: Placement> ClockRegisters<P, Q, R, S> {
    /// The clock owner over the blocks a test places.
    pub(crate) fn parts(
        hp_sys_clkrst: HpSysClkrstBootClock<P>,
        lp_aon_clkrst: LpAonClkrstCpll<Q>,
        pmu: PmuBootClock<R>,
        hp_alive_sys: HpAliveSysPllClock<S>,
    ) -> Self {
        Self {
            hp_sys_clkrst,
            lp_aon_clkrst,
            pmu,
            hp_alive_sys,
        }
    }
}

#[cfg(test)]
mod frequency_tests {
    use super::*;

    #[test]
    fn the_adoption_gives_each_profile_s_rate_and_fails_every_other_clock() {
        use oer_chips_family_boot::adoption::{CpuHz, CpuRate, UnsupportedCpuClock};
        for profile in [
            super::super::CpuProfile::Mhz160,
            super::super::CpuProfile::Mhz320,
        ] {
            let profile = profile.clock();
            let pll = profile.pll.expect("CPLL profile");
            assert_eq!(
                cpu_rate(profile.root, profile.dividers.cpu, false, pll),
                CpuRate::Integer(CpuHz::new(profile.rates.cpu_hz).expect("a profile's rate"))
            );
            assert_eq!(
                cpu_rate(profile.root, profile.dividers.cpu, true, pll),
                CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider)
            );
        }
        let pll = super::super::CPLL_320;
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 0, false, pll),
            CpuRate::Integer(CpuHz::new(40_000_000).expect("the crystal's rate"))
        );
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 1, false, pll),
            CpuRate::Integer(CpuHz::new(20_000_000).expect("half the crystal"))
        );
        assert_eq!(
            cpu_rate(CpuRoot::Xtal, 0, true, pll),
            CpuRate::Unsupported(UnsupportedCpuClock::FractionalDivider)
        );
        for root in [CpuRoot::RcFast, CpuRoot::PllF240m] {
            for fractional in [false, true] {
                assert_eq!(
                    cpu_rate(root, 0, fractional, pll),
                    CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate)
                );
            }
        }
        let mut pll = pll;
        pll.reference = U32::constant::<0>();
        assert_eq!(
            cpu_rate(CpuRoot::Cpll, 0, false, pll),
            CpuRate::Unsupported(UnsupportedCpuClock::UnknownRate)
        );
    }

    #[test]
    fn an_unmeasured_or_invalid_source_cannot_supply_a_delay_rate() {
        let mut pll = super::super::CPLL_320;
        assert_eq!(CpuFrequency::from_dividers(CpuRoot::RcFast, 0, pll), None);
        pll.reference = U32::constant::<0>();
        assert_eq!(CpuFrequency::from_dividers(CpuRoot::Cpll, 0, pll), None);
    }

    #[test]
    fn the_cpu_s_rates_are_the_crystal_and_every_profile_and_their_ends_follow() {
        let rates: std::vec::Vec<u32> = super::CPU_RATES.iter().map(|rate| rate.get()).collect();
        assert_eq!(rates, [40_000_000, 160_000_000, 320_000_000]);
        assert_eq!(super::SLOWEST_CPU.get(), 40_000_000);
        assert_eq!(super::FASTEST_CPU.get(), 320_000_000);
    }
}
