//! The ESP32-S31 bootstrap owners and memory/CPU profiles.
//! LP-fast, brownout and TRNG profiles live in `oer-chips-esp32s31-platform-bootstrap`.
//! The remaining facts for the `oer-chips-family-boot` sequences are:
//! the CPU clock profiles, the flash read commands and timing candidates,
//! the octal PSRAM's profile, the named boot waits and the boot budget below
//! the RTC watchdog the bootloader armed.
//!
//! Every bound below is checked against the budget when the crate compiles.
//! Where the vendor polls without a limit, the bound is this crate's,
//! stated with the poll it replaces; a first-boot stand run confirms it.

mod analog_clock;
mod brownout;
mod cache;
mod clock;
mod flash;
mod psram;
mod slow_clock;
mod soc;

pub use analog_clock::{AnalogMasterClock, AnalogMasterClockOn};
pub use brownout::{BROWNOUT_THRESHOLD, BrownoutLevel, BrownoutRegisters, ClockedBus};
pub use cache::{CacheMap, CacheRegisters};
pub use clock::{
    BusDividers, CPU_RATES, ClockRegisters, CpllDividers, CpuRoot, FASTEST_CPU, FlashClockWord,
    LpFastClock, LpFastSource, MemDivider, PsramSupplyLevel, RuntimeCpuClock, SLOWEST_CPU, XTAL_HZ,
};
pub use flash::{FlashRegisters, FlashTimingCandidate, FlashTimingWords};
pub use oer_chips_family_boot::{
    BootFailure,
    cache::{CacheGeometry, SuspendWaits},
    clock::{ClockRates, ClockWaits, CpuClockProfile},
    flash::{FlashGeometry, TuningWaits},
    mmu::MmuWindow,
    psram::{OctalPsramProfile, PsramWaits},
    wait::{BootBudget, BootDeadline, BootWait},
};
pub use psram::PsramRegisters;
pub use slow_clock::{RC_SLOW_COUNT_TIMEOUT, RC_SLOW_CYCLES, SlowClockCalibration};
pub use soc::Soc;

use crate::peripherals::analog_bus;
use oer_chips_esp32s31_pac::{lp_ana::LpAnaBrownout, ownership::AnalogBusPeripherals};
use oer_portable_bounded::bits::U32;
use oer_portable_time::Duration;

#[cfg(test)]
mod register_tests;
#[cfg(test)]
mod tests;

/// The flash MMU's window: MMU pages from `[memory] flash-xip`'s origin, 1024 entries of
/// the flash controller's table, each naming one of 2048 physical pages
/// (its 11-bit page field).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:19,75,85,93`
/// (`SOC_MMU_PAGE_SIZE`, `SOC_MMU_FLASH_VALID_VAL_MASK` 0x7ff,
/// `SOC_MMU_ENTRY_NUM`, `SOC_MMU_FLASH_VADDR_BASE`).
pub const FLASH_MMU_WINDOW: MmuWindow = MmuWindow {
    virtual_base: crate::system::memory::map::FLASH_XIP.origin(),
    page_bytes: crate::system::memory::map::MMU_PAGE_BYTES,
    first_entry: 0,
    entries: oer_chips_esp32s31_pac::spi_mem_c::MMU_ENTRIES as u16,
    physical_pages: oer_chips_esp32s31_pac::spi_mem_c::mmu_item_content::PADDR_MAX + 1,
};

/// The PSRAM MMU's window: MMU pages from `[memory] psram-window`'s origin, 1024 entries of
/// the PSRAM controller's table, each naming one of 1024 physical pages
/// (its 10-bit page field).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/soc/esp32s31/include/soc/ext_mem_defs.h:19,76,85,94`
/// (`SOC_MMU_PAGE_SIZE`, `SOC_MMU_PSRAM_VALID_VAL_MASK` 0x3ff,
/// `SOC_MMU_ENTRY_NUM`, `SOC_MMU_PSRAM_VADDR_BASE`).
pub const PSRAM_MMU_WINDOW: MmuWindow = MmuWindow {
    virtual_base: crate::system::memory::map::PSRAM_WINDOW.origin(),
    page_bytes: crate::system::memory::map::MMU_PAGE_BYTES,
    first_entry: 0,
    entries: oer_chips_esp32s31_pac::spi_mem_s::MMU_ENTRIES as u16,
    physical_pages: oer_chips_esp32s31_pac::spi_mem_s::mmu_item_content::PADDR_MAX + 1,
};

/// The brownout detector, the analog bus whose threshold it writes and the
/// bus master's clock, owned by the bootstrap.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Brownout {
    registers: BrownoutRegisters,
    analog: AnalogBusPeripherals,
    clock: AnalogMasterClock,
}

impl Brownout {
    /// Own the brownout part, the analog bus and its master's clock for the
    /// bootstrap.
    pub(crate) fn new(
        part: LpAnaBrownout,
        analog: AnalogBusPeripherals,
        clock: AnalogMasterClock,
    ) -> Self {
        Self {
            registers: BrownoutRegisters::new(part),
            analog,
            clock,
        }
    }

    /// Lend disjoint detector atoms and the owned analog bus to its driver,
    /// the bus's clock switched on until the lend ends.
    pub fn parts(&mut self) -> (&mut BrownoutRegisters, ClockedBus<'_>) {
        (
            &mut self.registers,
            ClockedBus::new(
                analog_bus::Master::new(&mut self.analog.i2c_ana_mst),
                self.clock.on(),
            ),
        )
    }
}

/// The CPU PLL's rate.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:448-453`
/// (`CLK_LL_PLL_320M_FREQ_MHZ`, the only CPLL rate, from the 40 MHz XTAL).
pub const CPLL_HZ: u32 = 320_000_000;

/// The CPU PLL's dividers for [`CPLL_HZ`]: feedback 8 over reference 1.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:422-440`
/// (`clk_ll_cpll_set_freq_mhz`: feedback 8, reference 1).
pub const CPLL_320: CpllDividers = CpllDividers {
    feedback: 8,
    reference: U32::constant::<1>(),
};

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
    pub const fn clock(self) -> CpuClockProfile<CpuRoot, BusDividers, CpllDividers> {
        let dividers = match self {
            Self::Mhz160 => BusDividers {
                cpu: 1,
                mem: MemDivider::Same,
                sys: 1,
                apb: 1,
            },
            Self::Mhz320 => BusDividers {
                cpu: 0,
                mem: MemDivider::Half,
                sys: 2,
                apb: 1,
            },
        };
        CpuClockProfile {
            root: CpuRoot::Cpll,
            pll: Some(CPLL_320),
            dividers,
            rates: rates(CPLL_HZ, dividers),
        }
    }
}

/// The rates `dividers` give from a root of `root_hz`: the CPU divides the
/// root, the memory and system clocks divide the CPU clock, the APB clock
/// divides the system clock, each by its code plus one.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:664-762`
/// (integer dividers and the CPU -> memory/system -> APB clock tree).
pub const fn rates(root_hz: u32, dividers: BusDividers) -> ClockRates {
    let cpu_hz = root_hz / (dividers.cpu as u32 + 1);
    let mem_hz = match dividers.mem {
        MemDivider::Same => cpu_hz,
        MemDivider::Half => cpu_hz / 2,
    };
    let sys_hz = cpu_hz / (dividers.sys as u32 + 1);
    ClockRates {
        cpu_hz,
        mem_hz,
        sys_hz,
        apb_hz: sys_hz / (dividers.apb as u32 + 1),
    }
}

/// The highest memory clock.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/rtc_clk.c:224`
/// (`MEM_CLK <= 160MHz`).
pub const MAX_MEM_HZ: u32 = 160_000_000;

const _: () = {
    if CpuProfile::Mhz160.clock().rates.cpu_hz != 160_000_000 {
        panic!("build-time check: CpuProfile::Mhz160.clock().rates.cpu_hz == 160_000_000")
    };
    if CpuProfile::Mhz320.clock().rates.cpu_hz != 320_000_000 {
        panic!("build-time check: CpuProfile::Mhz320.clock().rates.cpu_hz == 320_000_000")
    };
    if CpuProfile::Mhz160.clock().rates.mem_hz > MAX_MEM_HZ {
        panic!("build-time check: CpuProfile::Mhz160.clock().rates.mem_hz <= MAX_MEM_HZ")
    };
    if CpuProfile::Mhz320.clock().rates.mem_hz > MAX_MEM_HZ {
        panic!("build-time check: CpuProfile::Mhz320.clock().rates.mem_hz <= MAX_MEM_HZ")
    };
};

// Every profile stands at its place in `CpuProfile::ALL`.
const _: () = {
    let mut index = 0;
    while index < CpuProfile::ALL.len() {
        if CpuProfile::ALL[index].position() != index {
            panic!("CpuProfile::ALL holds every profile at its position");
        }
        index += 1;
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

/// The clock bring-up's waits.
pub const CLOCK_WAITS: ClockWaits = ClockWaits {
    // ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_clk.c:144`
    // polls `clk_ll_cpll_calibration_is_done` without a limit.
    calibration: const {
        match BootWait::new("cpll-calibration", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    // SOURCE: ESP-IDF 4d80c1b2
    // `components/esp_hw_support/port/esp32s31/rtc_clk.c:145`:
    // 10 µs after calibration completes ("wait for true stop").
    calibration_settle: const {
        match BootWait::new("cpll-settle", Duration::from_micros(10)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    // ESP-IDF 4d80c1b2 `clk_tree_ll.h:602-606` (`clk_ll_bus_update`) polls
    // `SOC_CLK_UPDATE` without a limit.
    update: const {
        match BootWait::new("clock-update", Duration::from_micros(100)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

/// The L1 cache's publication geometry: 64-byte lines, the data cache
/// written back twice, both instruction caches invalidated.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_rom/esp32s31/include/esp32s31/rom/cache.h:31,45,160-166`
/// (64-byte lines, data map 0x10, instruction map 0x03);
/// `components/esp_rom/patches/esp_rom_cache_writeback_esp32p4_esp32s31.c:39-50`;
/// `components/soc/esp32s31/register/soc/cache_reg.h:1633-1660`
/// (`SYNC_MAP`; `SYNC_SIZE` 28 bits).
pub const CACHE_GEOMETRY: CacheGeometry<CacheMap> = CacheGeometry {
    line_bytes: oer_chips_esp32s31_pac::cache::LINE_BYTES,
    data: CacheMap::Data,
    writeback_passes: 2,
    instruction: Some(CacheMap::BothInstructionCaches),
};

/// One sync command over a range of at most the stage-two image. ESP-IDF
/// 4d80c1b2 `components/esp_rom/patches/esp_rom_cache_writeback_esp32p4_esp32s31.c:39-50`
/// polls `SYNC_DONE` without a limit.
pub const CACHE_SYNC: BootWait = const {
    match BootWait::new("cache-sync", Duration::from_millis(50)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// The fetch suspension's waits: each replaces an unbounded poll of the
/// pinned rev0 ROM's `Cache_Suspend_L1_CORE0_ICache` and its callees
/// (`oer_chips_family_boot::cache`), and the same polls of
/// `Cache_Suspend_L1_CORE1_ICache` when the bootstrap opens hart 1's bus.
pub const SUSPEND_WAITS: SuspendWaits = SuspendWaits {
    autoload: const {
        match BootWait::new("icache-autoload", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    preload: const {
        match BootWait::new("icache-preload", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    sync: const {
        match BootWait::new("cache-sync-idle", Duration::from_millis(50)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    lock: const {
        match BootWait::new("cache-lock-idle", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    freeze: const {
        match BootWait::new("icache-freeze", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    thaw: const {
        match BootWait::new("icache-thaw", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
};

/// One user command of the flash or PSRAM command port: 64 bytes or a
/// 16-bit mode register at the bootloader's 80 MHz take microseconds. The
/// ROM's `Wait_SPI_Idle` and `SPI_read_data` poll `CMD.USR` without a
/// time limit (`oer_chips_family_boot::flash`); this bound is this crate's.
pub const COMMAND_WAIT: BootWait = const {
    match BootWait::new("spi-command", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// The flash timing sweep's waits.
pub const TUNING_WAITS: TuningWaits = TuningWaits {
    command: COMMAND_WAIT,
    suspend: SUSPEND_WAITS,
};

/// The flash of `capacity` bytes, the module's.
pub const fn flash_geometry(capacity: u32) -> FlashGeometry {
    FlashGeometry { capacity }
}

/// The candidate of the constants, each checked at build to fit its field.
const fn candidate<const DIN_MODE: u32, const DIN_NUM: u32, const EXTRA_DUMMY: u32>()
-> FlashTimingCandidate {
    FlashTimingCandidate {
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
pub const FLASH_TIMING_CANDIDATES: [FlashTimingCandidate; 12] = [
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

/// The PSRAM PHY supply's level, in millivolts.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/Kconfig.ldo:21-33`
/// (`ESP_LDO_VOLTAGE_PSRAM_DOMAIN`, default 1800 mV).
pub const PSRAM_SUPPLY_MV: u32 = 1800;

/// The external LDO's reference and multiplier codes nearest `millivolts`:
/// `vout = vref × (4 + mul) / 4 × 20`, `vref` 10 + dref below 9, else
/// 20 + 2 × (dref − 9); the first closest pair in order.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_pmu/esp32s31/include/hal/ldo_ll.h:61-94`
/// (`ldo_ll_voltage_to_dref_mul`, without eFuse calibration).
pub const fn psram_supply_level(millivolts: u32) -> PsramSupplyLevel {
    use oer_portable_bounded::Index;
    let mut best = u32::MAX;
    let mut level = (Index::<16>::constant::<0>(), Index::<8>::constant::<0>());
    // Each loop runs while its counter is a code of its field: the bound is
    // the loop's own condition.
    let mut code: u32 = 0;
    while let Ok(dref) = Index::<16>::new(code as usize) {
        let vref_20 = if code < 9 {
            10 + code
        } else {
            20 + (code - 9) * 2
        };
        let mut step: u32 = 0;
        while let Ok(mul) = Index::<8>::new(step as usize) {
            let vout = vref_20 * 1000 * (4000 + step * 1000);
            let diff = (millivolts * 80_000).abs_diff(vout);
            if diff < best {
                best = diff;
                level = (dref, mul);
            }
            step += 1;
        }
        code += 1;
    }
    PsramSupplyLevel {
        dref: U32::affine::<1, 0, 16>(level.0),
        mul: U32::affine::<1, 0, 8>(level.1),
    }
}

/// The memory PLL's rate, the PSRAM controllers' source.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:60-61`
/// (`AP_OCT_PSRAM_MPLL_DEFAULT_FREQ_MHZ` 500 at 250 MHz).
pub const MPLL_HZ: u32 = 500_000_000;

/// The octal PSRAM's clock.
pub const PSRAM_HZ: u32 = 250_000_000;

/// The board's octal PSRAM at 250 MHz, of `size` bytes (the module's).
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:33-38` (250 MHz:
/// read latency 6, write latency 3). The chip select's timing, the cache's
/// and the mode registers' dummy lengths are the port's
/// (`boot/psram.rs`).
pub const fn octal_psram(size: u32) -> OctalPsramProfile<PsramSupplyLevel> {
    OctalPsramProfile {
        supply: psram_supply_level(PSRAM_SUPPLY_MV),
        divider: (MPLL_HZ / PSRAM_HZ) as u8,
        read_latency: 6,
        write_latency: 3,
        size,
    }
}

const _: () = if !(MPLL_HZ.is_multiple_of(PSRAM_HZ) && MPLL_HZ / PSRAM_HZ <= u8::MAX as u32) {
    panic!("the PSRAM clock divides the memory PLL's")
};

/// The PSRAM bring-up's waits.
pub const PSRAM_WAITS: PsramWaits = PsramWaits {
    // SOURCE: ESP-IDF 4d80c1b2
    // `components/esp_hw_support/port/esp32s31/Kconfig.ldo:35-38`
    // (1000 µs) and `components/esp_hw_support/ldo/esp_ldo_regulator.c:92-119`
    // (current limit off before the voltage-stable delay).
    supply_settle: const {
        match BootWait::new("psram-supply", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("a boot wait has a nonzero bound"),
        }
    },
    command: COMMAND_WAIT,
    cache_sync: CACHE_SYNC,
};

const _: () = {
    let budget = BOOT_BUDGET;
    if !(budget.admits(COMMAND_WAIT)) {
        panic!("build-time check: budget.admits(COMMAND_WAIT)")
    };
    if !(budget.admits(PSRAM_WAITS.supply_settle)) {
        panic!("build-time check: budget.admits(PSRAM_WAITS.supply_settle)")
    };
    if !(budget.admits(CLOCK_WAITS.calibration)) {
        panic!("build-time check: budget.admits(CLOCK_WAITS.calibration)")
    };
    if !(budget.admits(CLOCK_WAITS.calibration_settle)) {
        panic!("build-time check: budget.admits(CLOCK_WAITS.calibration_settle)")
    };
    if !(budget.admits(CLOCK_WAITS.update)) {
        panic!("build-time check: budget.admits(CLOCK_WAITS.update)")
    };
    if !(budget.admits(CACHE_SYNC)) {
        panic!("build-time check: budget.admits(CACHE_SYNC)")
    };
    if !(budget.admits(SUSPEND_WAITS.autoload)) {
        panic!("build-time check: budget.admits(SUSPEND_WAITS.autoload)")
    };
    if !(budget.admits(SUSPEND_WAITS.preload)) {
        panic!("build-time check: budget.admits(SUSPEND_WAITS.preload)")
    };
    if !(budget.admits(SUSPEND_WAITS.sync)) {
        panic!("build-time check: budget.admits(SUSPEND_WAITS.sync)")
    };
    if !(budget.admits(SUSPEND_WAITS.lock)) {
        panic!("build-time check: budget.admits(SUSPEND_WAITS.lock)")
    };
    if !(budget.admits(SUSPEND_WAITS.freeze)) {
        panic!("build-time check: budget.admits(SUSPEND_WAITS.freeze)")
    };
    if !(budget.admits(SUSPEND_WAITS.thaw)) {
        panic!("build-time check: budget.admits(SUSPEND_WAITS.thaw)")
    };
};
