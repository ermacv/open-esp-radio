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
//! - the PSRAM: the memory PLL's references and calibration.
//!
//! What clocks and resets one block goes with that block, a device of its own:
//! [`FlashControllerClock`], [`PsramControllerClock`] and [`CacheClock`].
//!
//! A second device, [`CalibrationClock`], holds the word that selects the
//! clock timer group zero's frequency counter counts; its user is the slow
//! clock's measurement.
//!
//! Two more, [`TimerGroup0Clock`] and [`TimerGroup1Clock`], hold the timer
//! groups' clock and reset words; their users are the watchdogs' driver and who takes a group's
//! timer.
//!
//! One, [`BusMonitorClock`], holds the bus monitor's gate; its user is the runtime's start.
//!
//! And two for the crypto blocks (`crypto`): [`CryptoClocks`], the word of
//! every crypto block's gate and reset, and [`Reference240`], a source of their
//! clock.
//!
//! And [`VoltageMonitorClock`], the voltage monitor's clocks, and [`ModemClocks`], the modem's from
//! the tree.
//!
//! Who runs from the tree has its [`Share`], and the tree is the [`Trunk`] once they are out.
//!
//! The root clock has no off: the device is handed over running, and its
//! owner compares and writes, never resets it.

#[cfg(test)]
extern crate std;

use core::num::NonZeroU32;

use oer_portable_machine_mmio::{At, CommandBusy, Placement};
use oer_portable_values_bounded::bits::U32;
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_esp32s31_pac::{
    hp_sys_clkrst::{
        HpSysClkrstBootClock, ref_500m_ctrl0::RegRef500mSel, soc_clk_sel::RegSocClkSel,
    },
    instances,
};

/// The clock and reset block's place in the chip: its instance's base.
pub type Placed = At<instances::HpSysClkrst>;

/// The place of the cache's controller of the flash (`ip/espressif/spi-mem-c`), which [`FlashControllerClock`] clocks
/// and resets.
pub type FlashControllerPlaced = At<instances::Spi0>;

/// The place of the cache's controller of the PSRAM (`ip/espressif/spi-mem-s`), which [`PsramControllerClock`] clocks
/// and resets.
pub type PsramControllerPlaced = At<instances::Memspi2>;

/// The place of the caches (`ip/espressif/cache`), whose clocks and resets this block has ([`CacheClock`]).
pub type CachesPlaced = At<instances::Cache>;

/// The place of the command port to the flash (`ip/espressif/spi1-mem-c`), which [`FlashControllerClock`] clocks and
/// resets with the controller beside it.
pub type FlashPortPlaced = At<instances::Spi1>;

/// The place of the command port to the PSRAM (`ip/espressif/spi1-mem-s`), which [`PsramControllerClock`] clocks and
/// resets with the controller beside it.
pub type PsramPortPlaced = At<instances::Memspi3>;

mod bus_monitor;
mod cache;
mod calibration;
mod crypto;
mod flash;
mod modem;
mod psram;
mod shares;
#[cfg(test)]
mod tests;
mod timer_group;
mod voltage_monitor;

pub use bus_monitor::BusMonitorClock;
pub use cache::CacheClock;
pub use calibration::{CalibrationClock, RcSlowSelected};
pub use crypto::{
    AesClock, AesLine, CryptoClockWords, CryptoClocks, CryptoClocksOn, CryptoSource, CryptoViews,
    EccClock, EccLine, Reference240, ShaClock, ShaLine,
};
pub use flash::{
    FlashClock, FlashClockSource, FlashControllerClock, FlashControllerResets, ResetLine,
};
pub use modem::ModemClocks;
/// A clock gate's two states, as [`FlashClock`] holds its three.
pub use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;
/// A reset's two states, as [`PsramControllerClock::reset_controller`] takes them.
pub use oer_soc_espressif_esp32s31_pac::dictionaries::Reset;
/// The states of the modem's register bus, as the word that [`ModemClocks`] writes reads them.
pub use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::modem_ctrl0::RegModemClkEn;
pub use psram::PsramControllerClock;
pub use shares::{Reference160Open, Reference160Shut, Share, Shares, Trunk, holder, node};
pub use timer_group::{
    TimerGroup0Clock, TimerGroup0Kept, TimerGroup0Lent, TimerGroup0Open, TimerGroup0Running,
    TimerGroup1Clock, TimerGroup1Found, TimerGroup1Open, TimerGroup1Running,
};
pub use voltage_monitor::{VoltageMonitorClock, VoltageMonitorPlaced};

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

/// An integer divider whose field holds the divisor minus one, eight bits of it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Divider(u8);

impl Divider {
    /// The divider by `DIVISOR`; one that the field does not hold does not compile.
    ///
    /// ```compile_fail,E0080
    /// use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Divider;
    /// const BY_NOTHING: Divider = Divider::by::<0>();
    /// ```
    #[must_use]
    pub const fn by<const DIVISOR: u16>() -> Self {
        const {
            if DIVISOR == 0 || DIVISOR > 256 {
                panic!("the field holds divisors from 1 to 256");
            }
        }
        let [code, _] = DIVISOR.wrapping_sub(1).to_le_bytes();
        Self(code)
    }

    /// The divider whose field reads `code`.
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        Self(code)
    }

    /// The code of its field, for the block and for a diagnostic record.
    pub const fn code(self) -> u8 {
        self.0
    }

    /// `rate` behind it; `None` where that is no whole hertz.
    const fn behind(self, rate: Hertz) -> Option<Hertz> {
        rate.divided(NonZeroU32::MIN.saturating_add(self.0 as u32))
    }
}

/// The integer divider of every branch the CPU root feeds: each branch
/// divides its source, with the fractional parts zero.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:664-762`
/// (CPU from the root, memory/system from CPU, APB from system; divider
/// fields hold the integer divisor minus one).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BusDividers {
    pub cpu: Divider,
    pub mem: MemDivider,
    pub sys: Divider,
    pub apb: Divider,
}

/// The rates of the branches the CPU's root feeds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockRates {
    pub cpu: Hertz,
    pub mem: Hertz,
    pub sys: Hertz,
    pub apb: Hertz,
}

/// The rates `dividers` give from `root`: the CPU divides the
/// root, the memory and system clocks divide the CPU clock, the APB clock
/// divides the system clock. `None` where a branch is
/// left with no whole hertz.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:664-762`
/// (integer dividers and the CPU -> memory/system -> APB clock tree).
pub const fn rates(root: Hertz, dividers: BusDividers) -> Option<ClockRates> {
    let Some(cpu) = dividers.cpu.behind(root) else {
        return None;
    };
    let mem = match dividers.mem {
        MemDivider::Same => Some(cpu),
        MemDivider::Half => Divider::by::<2>().behind(cpu),
    };
    let (Some(mem), Some(sys)) = (mem, dividers.sys.behind(cpu)) else {
        return None;
    };
    match dividers.apb.behind(sys) {
        Some(apb) => Some(ClockRates { cpu, mem, sys, apb }),
        None => None,
    }
}

/// The highest memory clock.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/rtc_clk.c:224`
/// (`MEM_CLK <= 160MHz`).
pub const MAX_MEM: Hertz = Hertz::constant::<160_000_000>();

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
    cpu: Divider::by::<1>(),
    mem: MemDivider::Half,
    sys: Divider::by::<3>(),
    apb: Divider::by::<2>(),
};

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
    /// system's and the APB's, in that order; none where one has a fractional
    /// part, which no [`BusDividers`] says.
    pub fn dividers(&self) -> Option<BusDividers> {
        let clocks = &self.part;
        let (cpu, sys, apb) = (
            clocks.read_cpu_freq_ctrl0(),
            clocks.read_sys_freq_ctrl0(),
            clocks.read_apb_freq_ctrl0(),
        );
        let whole = cpu.reg_cpu_clk_div_numerator().get() == 0
            && sys.reg_sys_clk_div_numerator().get() == 0
            && apb.reg_apb_clk_div_numerator().get() == 0;
        let dividers = BusDividers {
            cpu: Divider::from_code(cpu.reg_cpu_clk_div_num()),
            mem: if clocks.read_mem_freq_ctrl0().reg_mem_clk_div_num() {
                MemDivider::Half
            } else {
                MemDivider::Same
            },
            sys: Divider::from_code(sys.reg_sys_clk_div_num()),
            apb: Divider::from_code(apb.reg_apb_clk_div_num()),
        };
        whole.then_some(dividers)
    }

    /// Write every divider with its fractional parts zero, then the root:
    /// staged, applied only by the next [`start_update`](Self::start_update).
    pub fn stage(&mut self, root: CpuRoot, dividers: BusDividers) {
        let clocks = &mut self.part;
        let zero = U32::constant::<0>();
        clocks.modify_cpu_freq_ctrl0(|w| {
            w.set_reg_cpu_clk_div_num(dividers.cpu.code())
                .set_reg_cpu_clk_div_numerator(zero)
                .set_reg_cpu_clk_div_denominator(zero);
        });
        clocks.modify_mem_freq_ctrl0(|w| {
            w.assign_reg_mem_clk_div_num(dividers.mem == MemDivider::Half);
        });
        clocks.modify_sys_freq_ctrl0(|w| {
            w.set_reg_sys_clk_div_num(dividers.sys.code())
                .set_reg_sys_clk_div_numerator(zero)
                .set_reg_sys_clk_div_denominator(zero);
        });
        clocks.modify_apb_freq_ctrl0(|w| {
            w.set_reg_apb_clk_div_num(dividers.apb.code())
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

    /// Open the gate of the 160 MHz reference, a third of the 480 MHz PLL; its divider stays at its
    /// reset's. Two run from it: the loop of the automatic voltage and the radio. The chip's reset
    /// leaves it open (`HW_S31_CONSOLE_WORDS_AS_RECEIVED_20261129`), and that says nothing of who
    /// answers for it, so the owner of the PLL's chain writes it once,
    /// before any share is out. It is shut for those two shares alone ([`Trunk::shut_reference_160m`]).
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hal_clock/esp32s31/include/hal/clk_gate_ll.h:321-327`.
    pub fn open_reference_160m(&mut self) -> Reference160Open {
        self.gate_reference_160m(ClockGate::Enabled);
        Reference160Open(())
    }

    /// Its gate as it stands, for a diagnostic record. Writes nothing.
    pub fn observe_reference_160m(&self) -> ClockGate {
        self.part.read_ref_160m_ctrl0().reg_ref_160m_clk_en()
    }

    /// Its gate, as [`Trunk::shut_reference_160m`] shuts it and opens it again.
    fn gate_reference_160m(&mut self, gate: ClockGate) {
        self.part.modify_ref_160m_ctrl0(|w| {
            w.set_reg_ref_160m_clk_en(gate);
        });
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

    /// Let the 480 MHz PLL's calibration run: `BBPLL_CAL_STOP` cleared.
    ///
    /// SOURCE: ESP_IDF_4D59230D_S31_BBPLL_CALIBRATION.
    pub fn start_baseband_pll_calibration(&mut self) {
        self.part.modify_ana_pll_ctrl0(|w| {
            w.clear_reg_bbpll_cal_stop();
        });
    }

    /// Whether the 480 MHz PLL's calibration has ended (`BBPLL_CAL_END`).
    pub fn baseband_pll_calibrated(&self) -> bool {
        self.part.read_ana_pll_ctrl0().reg_bbpll_cal_end()
    }

    /// Whether it is held stopped (`BBPLL_CAL_STOP`), for a diagnostic record.
    pub fn baseband_pll_calibration_is_stopped(&self) -> bool {
        self.part.read_ana_pll_ctrl0().reg_bbpll_cal_stop()
    }

    /// Stop the 480 MHz PLL's calibration: `BBPLL_CAL_STOP` set.
    pub fn stop_baseband_pll_calibration(&mut self) {
        self.part.modify_ana_pll_ctrl0(|w| {
            w.set_reg_bbpll_cal_stop();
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

    /// The memory PLL's references: the 25-MHz and 50-MHz dividers, then
    /// the 500-MHz reference from the memory PLL.
    ///
    /// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`
    /// (the 500-MHz reference from MPLL).
    pub fn set_memory_pll_references(&mut self, dividers: ReferenceDividers) {
        self.part.modify_ref_25m_ctrl0(|w| {
            w.set_reg_ref_25m_clk_div_num(dividers.reference_25m.code());
        });
        self.part.modify_ref_50m_ctrl0(|w| {
            w.set_reg_ref_50m_clk_div_num(dividers.reference_50m.code());
        });
        self.part.modify_ref_500m_ctrl0(|w| {
            w.set_reg_ref_500m_sel(RegRef500mSel::Mpll);
        });
    }
}

/// The dividers of the memory PLL's 25-MHz and 50-MHz references.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReferenceDividers {
    /// The 25-MHz reference's divider.
    pub reference_25m: Divider,
    /// The 50-MHz reference's divider.
    pub reference_50m: Divider,
}
