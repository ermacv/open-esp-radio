#![no_std]

//! The board's octal PSRAM, brought up cold by the bootstrap, mapped
//! into its MMU window from its first page and lent as one byte slice. Before the loan it can go
//! to half sleep with its clocks off and come back (`half_sleep`, `wake`), and be taken down whole,
//! its supply the last (`take_down`, `AtRest::cut_supply`).
//!
//! [`bring_up`] runs, in this order, over the devices the bootstrap lends
//! ([`PsramDevices`]) and the PSRAM MMU it gives away ([`PsramMmu`]):
//!
//! 1. the controller's bus clock opened, its reset asserted and released,
//!    the memory PLL selected as its source;
//! 2. the PHY's supply: current limited, level set, ripple suppressed, powered,
//!    current unlimited, then held for its settle;
//! 3. the memory PLL: its references set, its calibration let run, then powered and kept in
//!    the PMU's active state. It calibrates by itself as it gets its power, with its analog
//!    values as its reset leaves them (HW_S31_MPLL_START_20261224): the end of that is
//!    waited for, and its running out stops nothing. Then the vendor's values, the
//!    capacitor and the reference with the divider at 9 about them, his start, the divider
//!    at 24, his wait and his stop. The PLL has a hold to be at its rate again, and the
//!    controller's function clock is opened.
//!    **Three departures from his order**: he writes his values at once after the power,
//!    without the first wait; he leaves the stop as the last start left it; he holds nothing
//!    after the divider, where his own code takes 8.7 us. The PLL's words and bytes end as
//!    his do, on three boards (HW_S31_MPLL_VALUES_20261224). A start in the cold was not
//!    tried;
//! 4. the controller's and the command port's bus clocks, the DLL, the
//!    pads and the chip select's timing;
//! 5. the mode registers: MR0 (read latency, fixed latency, drive
//!    strength), MR4 (write latency), MR8 (burst of 2 KiB with row-boundary
//!    crossing, x8), each read then written back as a pair, then MR2's
//!    density read and compared with the profile's size;
//! 6. the read point, searched for ([`read_point`]): test data written through
//!    the command port, read back at each point of the walk, and the middle of
//!    the window taken; a window narrower than the program's least is a
//!    failure. Until here the port reads at the point without a delay, and
//!    nothing else reads the PSRAM;
//! 7. the cache's octal DDR access, then the size mapped from the PSRAM's first page into the MMU's window
//!    ([`mmu::map`](oer_soc_espressif_family_boot::mmu::map)), its memory
//!    given to the data cache's engine, which drops its lines and gives it
//!    back;
//! 8. the MMU's owner retired and the mapped bytes lent.
//!
//! Every step before the mapping keeps the MMU's owner: a failure gives it back
//! ([`NotMapped`]). After it no owner can map the window again, so the
//! slice is the one loan of the PSRAM's bytes.
//!
//! SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/esp32s31.rs:136-187` (steps
//! 1, 3-7), `esp-hal/src/soc/esp32s31/clocks.rs:283-351` (steps 2 and 3:
//! the supply before the PLL, 1000 µs after it),
//! `esp-hal/src/psram/oct_hex.rs:189-253` (step 5), `:9-21` (the density;
//! its fallback to 32 MiB is not kept) and `:347-460` (the command port;
//! the ignored command timeout is not kept); ESP-IDF 4d80c1b2
//! `components/esp_psram/device/esp_psram_impl_ap_oct.c:70-131` (the mode
//! registers' fields), `:418-475` (the order and the densities) and
//! `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:200-208`
//! (the memory PLL's power); ESP-IDF b30ad8ba, the same file `:551` (the wait).

#[cfg(test)]
extern crate std;

use oer_ip_espressif_cache_block::{Lines, LinesRefused};
use oer_ip_espressif_i2c_ana_mst_block::{Fault, Master, space::Request};
use oer_ip_espressif_spi_mem_s_block::{PsramController, PsramMmu};
use oer_ip_espressif_spi1_mem_s_block::PsramCommandPort;
use oer_portable_bus_byte_registers::FieldValue;
use oer_portable_machine_mmio::Placement;
use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_portable_values_bounded::{Index, Length, bits::U32};
use oer_portable_values_counter::Hertz;
use oer_portable_values_voltage::Microvolts;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, PsramControllerClock, PsramControllerPlaced,
};
use oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::PsramPads;
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::MemoryPllDivider;
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, Plls, PsramSupplyLevel};
use oer_soc_espressif_esp32s31_layout::memory;
use oer_soc_espressif_family_boot::{
    BootFailure,
    wait::{BootWait, WaitFailure},
};

pub mod read_point;
#[cfg(any(test, target_arch = "riscv32"))]
mod rest;
#[cfg(any(test, target_arch = "riscv32"))]
mod sequence;
#[cfg(any(test, target_arch = "riscv32"))]
mod unclocked;
#[cfg(target_arch = "riscv32")]
pub use {
    rest::{AtRest, HalfAsleep, Mapped, NotAsleep, StillAsleep, half_sleep, take_down, wake},
    sequence::bring_up,
    unclocked::{Unclocked, WayBack},
};

#[cfg(test)]
mod tests;

/// The PSRAM MMU window's first virtual address: `[memory] psram-window`'s
/// origin, the chip facts' rendered value.
pub(crate) const WINDOW_BASE: Address<Image> = Address::new(memory::PSRAM_WINDOW.start);

/// The PSRAM window's bytes, `[memory] psram-window`'s length: the most a profile's size can be.
pub const WINDOW_BYTES: usize = const {
    match memory::PSRAM_WINDOW
        .end
        .checked_sub(memory::PSRAM_WINDOW.start)
    {
        Some(bytes) => bytes as usize,
        None => panic!("a rendered window ends after its start"),
    }
};

/// The PSRAM's size in bytes, at most its window's.
pub type Size = Length<WINDOW_BYTES>;

/// The memory PLL's rate, the PSRAM controllers' source.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:60-61`
/// (`AP_OCT_PSRAM_MPLL_DEFAULT_FREQ_MHZ` 500 at 250 MHz).
pub const MEMORY_PLL: Hertz = Hertz::constant::<500_000_000>();

/// The octal PSRAM's clock.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_psram/device/esp_psram_impl_ap_oct.c:60-61`.
pub const PSRAM_CLOCK: Hertz = Hertz::constant::<250_000_000>();

/// The wait of each poll of a command port's transaction, the port idle
/// and the transaction's end, each from its own start (the set-up between
/// them is the CPU's time, of no wait): the longest transaction a port runs (a 16-bit command, a
/// 32-bit address, 64 dummy cycles and sixteen words in, 8D-8D-8D) at the
/// port's bus clock, [`PSRAM_CLOCK`], rounded up to a whole microsecond.
/// The ROM's `esp_rom_spi_cmd_config` and its callers poll `CMD.USR`
/// without a time limit; this bound is the driver's.
pub const TRANSACTION_WAIT: BootWait = const {
    let longest = oer_portable_bus_contracts_command_port::OctalDdr.longest_cycles();
    match BootWait::new(
        "psram-transaction",
        CounterRate::new(PSRAM_CLOCK).time_up(longest.wide()),
    ) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
};

/// The memory PLL's analog values, in the order they are written.
///
/// SOURCE: ESP-IDF b30ad8ba
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:535-553`
/// (`clk_ll_mpll_set_config`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryPllAnalog {
    /// The calibration's capacitor code.
    pub capacitor: FieldValue<Request>,
    /// The capacitor's calibration enabled, before the divider and the reference change.
    pub enable: FieldValue<Request>,
    /// The reference.
    pub reference: FieldValue<Request>,
    /// The capacitor's calibration disabled again.
    pub disable: FieldValue<Request>,
}

/// The board's octal PSRAM, at 250 MHz from the 500-MHz memory PLL.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PsramProfile {
    /// The PSRAM's size: the board's, which MR2's density must name.
    size: Size,
    /// The memory PLL's analog values.
    memory_pll_analog: MemoryPllAnalog,
    /// The PHY supply's level.
    supply: PsramSupplyLevel,
    /// How the read point is searched for.
    search: read_point::ReadSearch,
}

impl PsramProfile {
    /// The PSRAM's size.
    pub const fn size(&self) -> Size {
        self.size
    }

    /// The memory PLL's analog values.
    pub const fn memory_pll_analog(&self) -> MemoryPllAnalog {
        self.memory_pll_analog
    }

    /// How the read point is searched for.
    pub const fn search(&self) -> read_point::ReadSearch {
        self.search
    }

    /// The PHY supply's level.
    pub const fn supply(&self) -> PsramSupplyLevel {
        self.supply
    }

    /// The same PSRAM with its PHY supplied at `level`, what gives the nominal voltage on
    /// one chip, in place of the level computed for every chip.
    #[must_use]
    pub const fn with_supply(self, level: PsramSupplyLevel) -> Self {
        Self {
            supply: level,
            ..self
        }
    }

    /// The octal PSRAM of `size` bytes, its memory PLL's analog values
    /// `memory_pll_analog`, its read point found by `search`. Its supply's level is computed for 1.8 V, and its clocks and
    /// latencies are this driver's ([`MEMORY_PLL`], [`PSRAM_CLOCK`]).
    ///
    /// # Errors
    ///
    /// No byte, or more than the data cache drops by one command: a board's
    /// profile is a constant, so such a size does not build.
    pub const fn octal(
        size: Size,
        memory_pll_analog: MemoryPllAnalog,
        search: read_point::ReadSearch,
    ) -> Result<Self, LinesRefused> {
        match Lines::cover(WINDOW_BASE, Offset::new(size.to_u32())) {
            Ok(_) => Ok(Self {
                size,
                memory_pll_analog,
                supply: SUPPLY,
                search,
            }),
            Err(refused) => Err(refused),
        }
    }
}

/// The voltage the PHY's supply is computed for.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hw_support/port/esp32s31/Kconfig.ldo:21-33`
/// (`ESP_LDO_VOLTAGE_PSRAM_DOMAIN`, default 1800 mV).
const NOMINAL: Microvolts = Microvolts::from_millivolts(1800);

/// The level nearest [`NOMINAL`], the first closest pair of codes in order, as the vendor
/// looks for it (`ldo_ll_voltage_to_dref_mul`).
const SUPPLY: PsramSupplyLevel = const {
    let mut best: Option<PsramSupplyLevel> = None;
    // Each loop runs while its counter is a code of its field: the bound is
    // the loop's own condition.
    let mut code = 0;
    while let Ok(dref) = Index::<16>::new(code) {
        let mut step = 0;
        while let Ok(mul) = Index::<8>::new(step) {
            let level = PsramSupplyLevel {
                dref: U32::affine::<1, 0, 16>(dref),
                mul: U32::affine::<1, 0, 8>(mul),
            };
            best = match best {
                Some(nearest) if off_nominal(nearest) <= off_nominal(level) => Some(nearest),
                _ => Some(level),
            };
            step += 1;
        }
        code += 1;
    }
    match best {
        Some(level) => level,
        None => panic!("the regulator has a level"),
    }
};

/// How far `level` is from [`NOMINAL`], in microvolts.
const fn off_nominal(level: PsramSupplyLevel) -> u32 {
    level.voltage().get().abs_diff(NOMINAL.get())
}

/// The named waits of the bring-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PsramWaits {
    /// The PHY supply's settle after it is powered, a hold.
    pub supply_settle: BootWait,
    /// The end of the memory PLL's calibration.
    pub memory_pll_calibration: BootWait,
    /// The memory PLL at its rate after its divider's last write, a hold.
    pub memory_pll_rate: BootWait,
    /// Each wait of each analog transaction of the memory PLL.
    pub memory_pll_transaction: BootWait,
    /// Each poll of a command port's transaction, the port idle and its
    /// end, each from its own start ([`TRANSACTION_WAIT`] the driver's).
    pub transaction: BootWait,
    /// Each poll of the data cache's invalidation of the window: the sync
    /// engine idle, its start and its end.
    pub cache_sync: BootWait,
    /// The chip select low, which wakes the die from its half sleep, a hold.
    pub half_sleep_pulse: BootWait,
    /// From there to the die's first access, a hold.
    pub half_sleep_exit: BootWait,
}

/// The waits of each of this driver's operations, with `cache_sync`, the caches' own.
pub const fn waits(cache_sync: BootWait) -> PsramWaits {
    PsramWaits {
        // SOURCE: ESP-IDF v6.1 `components/esp_hal_mspi/esp32s31/include/hal/psram_ctrlr_ll.h:961`.
        half_sleep_pulse: const {
            match BootWait::new("psram-wake", Duration::from_micros(3)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        // SOURCE: ESP-IDF v6.1 `components/esp_pm/Kconfig:305-312`, the default.
        half_sleep_exit: const {
            match BootWait::new("psram-awake", Duration::from_micros(150)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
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
        // The vendor's `clk_ll_mpll_set_config` (ESP-IDF b30ad8ba `clk_tree_ll.h:551`)
        // polls without a limit; the CPU PLL's bound is kept for this one. From its power
        // to its calibration's end the PLL took 2591 cycles of the CPU, 8.1 us at 320 MHz
        // (HW_S31_MPLL_START_20261224).
        memory_pll_calibration: const {
            match BootWait::new("psram-mpll-calibration", Duration::from_millis(1)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        // The longest a settle may be. SOURCE: ESP-IDF b30ad8ba `clk_tree_ll.h:549-553` and
        // what follows it: his code takes at least 8.7 us from the divider's last write to the
        // function clock, by a count of its instructions, and names no time.
        memory_pll_rate: const {
            match BootWait::new("psram-mpll-rate", Duration::from_micros(20)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        // Ours, as the threshold's of the brownout: the vendor's `regi2c_write_mask` waits
        // without a bound.
        memory_pll_transaction: const {
            match BootWait::new("psram-mpll-analog", Duration::from_millis(1)) {
                Ok(wait) => wait,
                Err(_) => panic!("a boot wait has a nonzero bound"),
            }
        },
        transaction: TRANSACTION_WAIT,
        cache_sync,
    }
}

/// The devices the bring-up writes, lent by the bootstrap, or by a program that takes the PSRAM out of its clocks.
pub struct PsramDevices<
    'a,
    A = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Placed,
    B = oer_soc_espressif_esp32s31_ip_pmu_block::Placed,
    C = oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::Placed,
    D = oer_soc_espressif_esp32s31_ip_pmu_block::Placed,
    E = PsramControllerPlaced,
    F = oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::PsramPortPlaced,
    G = oer_soc_espressif_esp32s31_ip_iomux_mspi_pin_block::Placed,
    N = oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::Placed,
    Q = oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::Placed,
> where
    A: Placement,
    B: Placement,
    C: Placement,
    D: Placement,
    E: Placement,
    F: Placement,
    G: Placement,
    N: Placement,
    Q: Placement,
{
    /// The memory PLL's references and its calibration.
    pub clocks: &'a mut BootClocks<A>,
    /// The controller's bus and function clocks and its reset.
    pub clock: &'a mut PsramControllerClock<A>,
    /// The PHY's supply and the memory PLL's immediate power ties.
    pub power: &'a mut BootPower<B>,
    /// The memory PLL's 500-MHz clock gate.
    pub gates: &'a mut PllGates<C>,
    /// The memory PLL's feedback divider.
    pub divider: &'a mut MemoryPllDivider<Q>,
    /// The analog bus's master, its clock on, for the memory PLL's analog values.
    pub analog: Master<'a, N>,
    /// The memory PLL's power in the PMU's active state.
    pub active: &'a mut ActivePower<Plls, D>,
    /// The cache's controller.
    pub controller: &'a mut PsramController<E>,
    /// The command port.
    pub port: &'a mut PsramCommandPort<F>,
    /// The PSRAM's pads.
    pub pads: &'a mut PsramPads<G>,
}

/// Why the PSRAM did not come up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsramStartFailure {
    /// A named wait passed its bound or the boot's deadline.
    Wait(WaitFailure),
    /// An analog transaction of the memory PLL did not end: the bus's fault.
    Analog(Fault<WaitFailure>),
    /// MR2 holds a density code the model does not name.
    UnsupportedDensity(u8),
    /// MR2's density differs from the profile's size.
    DensityMismatch { found: Size },
    /// The search's longest run of good points is narrower than the least of the
    /// profile, or there is none.
    ReadWindow {
        found: Option<read_point::ReadWindow>,
    },
    /// The mapping failed.
    Mapping(BootFailure),
    /// The data cache's engine does not take the mapped memory's lines.
    NotDropped(LinesRefused),
}

impl From<WaitFailure> for PsramStartFailure {
    fn from(failure: WaitFailure) -> Self {
        Self::Wait(failure)
    }
}

/// A bring-up that lent nothing: the MMU's owner, kept, and why.
#[derive(Debug, Eq, PartialEq)]
pub struct NotMapped<M = PsramMmu<PsramControllerPlaced>> {
    pub(crate) mmu: M,
    pub(crate) failure: PsramStartFailure,
}

impl<M> NotMapped<M> {
    /// Why the bring-up stopped.
    pub const fn failure(&self) -> PsramStartFailure {
        self.failure
    }

    /// The MMU's owner and the failure.
    pub fn into_parts(self) -> (M, PsramStartFailure) {
        (self.mmu, self.failure)
    }
}
