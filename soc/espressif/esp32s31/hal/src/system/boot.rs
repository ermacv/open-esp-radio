//! The ESP32-S31 bootstrap owners and memory/CPU profiles.
//! LP-fast, brownout and TRNG profiles live in `oer-soc-espressif-esp32s31-bootstrap`.
//! The remaining facts for the `oer-soc-espressif-family-boot` sequences are:
//! the CPU clock profiles, the flash read commands and timing candidates,
//! the named boot waits and the boot budget below
//! the RTC watchdog the bootloader armed.
//!
//! Every bound below is checked against the budget when the crate compiles.
//! Where the vendor polls without a limit, the bound is this crate's,
//! stated with the poll it replaces; a first-boot stand run confirms it.

mod analog_clock;
mod clock;
mod clock_tree;
mod early_console;
mod soc;

pub use analog_clock::{
    AnalogBus, AnalogBusOn, AnalogMasterClock, AnalogMasterClockOn, LoadersBus,
};
pub use clock::{
    CPU_RATES, FASTEST_CPU, MEMORY_PLL_DHREF, MEMORY_PLL_IR_CAL_ENX_CAP_CLEAR,
    MEMORY_PLL_IR_CAL_ENX_CAP_SET, MEMORY_PLL_IR_CAL_EXT_CAP, SLOWEST_CPU,
};
pub use clock_tree::{BootClockTree, Clocks, RunningClocks, SharedClockTree};
pub use early_console::{
    EARLY_PATIENCE, EARLY_RECORD_LONGEST, EarlyConsole, EarlyWaits, early_record_at,
};
pub use oer_soc_espressif_family_boot::{
    BootFailure,
    wait::{BootBudget, BootDeadline, BootWait},
};
pub use soc::Soc;

/// The PSRAM's devices as the root hands them to the bootstrap: the
/// cache's controller, the command port and the pads, which the PSRAM's
/// driver is lent, and the PSRAM MMU, which it takes and retires with its
/// loan of the PSRAM's bytes.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct PsramParts {
    pub clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerClock,
    pub controller: oer_ip_espressif_spi_mem_s_block::PsramController<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerPlaced,
    >,
    pub port: oer_ip_espressif_spi1_mem_s_block::PsramCommandPort<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramPortPlaced,
    >,
    pub pads: oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::PsramPads,
    pub mmu: oer_ip_espressif_spi_mem_s_block::PsramMmu<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramControllerPlaced,
    >,
}

/// The flash's two controllers as the root hands them to the bootstrap,
/// which the flash's driver owns: the cache-side controller, with the
/// flash MMU, the command port, and the word of their clock and reset.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct FlashParts {
    pub clock: oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::FlashControllerClock,
    pub controller: oer_ip_espressif_spi_mem_c_block::FlashController<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::FlashControllerPlaced,
    >,
    pub port: oer_ip_espressif_spi1_mem_c_block::FlashCommandPort<
        oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::FlashPortPlaced,
    >,
}

use oer_ip_espressif_spi_mem_c_block::InputTiming;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BusDividers, ClockRates, CpuRoot, MAX_MEM, MemDivider, rates,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{CPLL, CPLL_320, CpllDividers};

#[cfg(test)]
mod register_tests;
#[cfg(test)]
mod tests;

/// One CPU clock profile: what the bootstrap gives the CPU clock driver,
/// each value in its block's type, and the rates they give.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpuClockProfile {
    /// The root the CPU runs from.
    pub root: CpuRoot,
    /// The CPU PLL's pair, when the root is that PLL.
    pub pll: Option<CpllDividers>,
    /// The divider of every branch.
    pub dividers: BusDividers,
    /// The rates the root and the dividers give.
    pub rates: ClockRates,
}

/// An image's CPU clock profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuProfile {
    /// 160 MHz, for an image that asks for it.
    Mhz160,
    /// 320 MHz, the [default](Self::DEFAULT).
    Mhz320,
}

impl CpuProfile {
    /// Every image's profile unless it asks for another.
    ///
    /// SOURCE: ESP-IDF v6.1.0 fff9895c
    /// `components/esp_system/port/soc/esp32s31/Kconfig.cpu:1-4`
    /// (`ESP_DEFAULT_CPU_FREQ_MHZ` defaults to 320 MHz outside FPGA and
    /// clock bring-up bypass).
    pub const DEFAULT: Self = Self::Mhz320;

    /// Every profile, in the order of [`position`](Self::position).
    pub const ALL: [Self; 2] = [Self::Mhz160, Self::Mhz320];

    /// The profile's place in [`ALL`](Self::ALL). A new profile does not
    /// compile until it has a place here, and the check below refuses a
    /// place that [`ALL`](Self::ALL) does not hold.
    pub const fn position(self) -> usize {
        match self {
            Self::Mhz160 => 0,
            Self::Mhz320 => 1,
        }
    }

    /// The profile's root, PLL, dividers and rates.
    ///
    /// SOURCE: ESP-IDF 4d80c1b2
    /// `components/esp_hw_support/port/esp32s31/rtc_clk.c:222-253`
    /// (`rtc_clk_cpu_freq_to_cpll_mhz`: 160 MHz divisors 2/1/2/2;
    /// 320 MHz divisors 1/2/3/2). The register codes are divisor minus one
    /// (`components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:664-750`).
    pub const fn clock(self) -> CpuClockProfile {
        const SLOW: BusDividers = BusDividers {
            cpu: 1,
            mem: MemDivider::Same,
            sys: 1,
            apb: 1,
        };
        const FAST: BusDividers = BusDividers {
            cpu: 0,
            mem: MemDivider::Half,
            sys: 2,
            apb: 1,
        };
        /// The rates of each behind the CPU PLL.
        const RATES: (ClockRates, ClockRates) = match (rates(CPLL, SLOW), rates(CPLL, FAST)) {
            (Some(slow), Some(fast)) => (slow, fast),
            _ => panic!("every branch of a profile runs"),
        };
        let (dividers, rates) = match self {
            Self::Mhz160 => (SLOW, RATES.0),
            Self::Mhz320 => (FAST, RATES.1),
        };
        CpuClockProfile {
            root: CpuRoot::Cpll,
            pll: Some(CPLL_320),
            dividers,
            rates,
        }
    }
}

const _: () = {
    if CpuProfile::Mhz160.clock().rates.cpu.get() != 160_000_000 {
        panic!("build-time check: CpuProfile::Mhz160.clock().rates.cpu.get() == 160_000_000")
    };
    if CpuProfile::Mhz320.clock().rates.cpu.get() != 320_000_000 {
        panic!("build-time check: CpuProfile::Mhz320.clock().rates.cpu.get() == 320_000_000")
    };
    if CpuProfile::Mhz160.clock().rates.mem.get() > MAX_MEM.get() {
        panic!("build-time check: CpuProfile::Mhz160.clock().rates.mem.get() <= MAX_MEM")
    };
    if CpuProfile::Mhz320.clock().rates.mem.get() > MAX_MEM.get() {
        panic!("build-time check: CpuProfile::Mhz320.clock().rates.mem.get() <= MAX_MEM")
    };
};

// Every profile stands at its place in `CpuProfile::ALL`.
const _: () = {
    let mut index = 0;
    let mut left: &[CpuProfile] = &CpuProfile::ALL;
    while let [profile, rest @ ..] = left {
        if profile.position() != index {
            panic!("CpuProfile::ALL holds every profile at its position");
        }
        index += 1;
        left = rest;
    }
};

/// The RTC watchdog's timeout as the ESP-IDF bootloader arms it, counted
/// from the bootloader's start.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/bootloader/Kconfig.projbuild:311-315`
/// (`CONFIG_BOOTLOADER_WDT_TIME_MS`, 9000 by default) and
/// `components/bootloader_support/src/bootloader_init.c:91-99`.
pub const BOOTLOADER_RTC_WATCHDOG: Duration = Duration::from_secs(9);

/// The bootstrap's whole bring-up, from its first wait to its hand-off. It
/// leaves the bootloader the rest of [`BOOTLOADER_RTC_WATCHDOG`].
pub const BOOT_BUDGET: BootBudget =
    match BootBudget::below(Duration::from_secs(2), BOOTLOADER_RTC_WATCHDOG) {
        Some(budget) => budget,
        None => panic!("the boot budget lies below the bootloader's RTC watchdog"),
    };

/// One user command of the flash's command port: 64 bytes at the
/// bootloader's 80 MHz take microseconds. The
/// ROM's `Wait_SPI_Idle` and `SPI_read_data` poll `CMD.USR` without a
/// time limit; this bound is this crate's.
pub const COMMAND_WAIT: BootWait = const {
    match BootWait::new("spi-command", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// The candidate of the constants, each checked at build to fit its field.
const fn candidate<const DIN_MODE: u32, const DIN_NUM: u32, const EXTRA_DUMMY: u32>() -> InputTiming
{
    InputTiming {
        din_mode: U32::constant::<DIN_MODE>(),
        din_num: U32::constant::<DIN_NUM>(),
        extra_dummy: U32::constant::<EXTRA_DUMMY>(),
    }
}

/// The 120-MHz STR timing candidates, in the sweep's order: input delay
/// mode, delay number and extra dummy cycles.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_mspi/mspi_timing_tuning/port/esp32p4/mspi_timing_tuning_configs.h:79`
/// (`MSPI_TIMING_FLASH_CONFIG_TABLE_CORE_CLK_120M_MODULE_CLK_120M_STR_MODE`).
/// This is the related P4 block's table selected for this sweep.
pub const FLASH_TIMING_CANDIDATES: [InputTiming; 12] = [
    candidate::<2, 0, 1>(),
    candidate::<0, 0, 0>(),
    candidate::<2, 2, 2>(),
    candidate::<2, 1, 2>(),
    candidate::<2, 0, 2>(),
    candidate::<0, 0, 1>(),
    candidate::<2, 2, 3>(),
    candidate::<2, 1, 3>(),
    candidate::<2, 0, 3>(),
    candidate::<0, 0, 2>(),
    candidate::<2, 2, 4>(),
    candidate::<2, 1, 4>(),
];

const _: () = {
    let budget = BOOT_BUDGET;
    if !(budget.admits(COMMAND_WAIT)) {
        panic!("build-time check: budget.admits(COMMAND_WAIT)")
    };
};
