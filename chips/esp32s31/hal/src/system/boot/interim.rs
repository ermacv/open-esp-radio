//! The interim implementations of the family's boot traits over the clock
//! tree's ip devices, which the family's flash and PSRAM sequences still
//! take. Each goes with the slice of tasks/711 that moves its sequence into
//! a chip driver:
//!
//! - [`BootClockTree`]'s `FlashClockRegisters`: the flash's slice;
//! - [`BootClockTree`]'s `MemoryClockRegisters`: the PSRAM's slice;
//! - [`ActivePlls`]' `ActivePllPower`: the PSRAM's slice.
//!
//! Each method is one atom of a device, or two in the order the trait's
//! sequence wrote them before; no method decides.

use crate::peripherals::analog_bus::Request;
use oer_chips_esp32s31_ip_hp_alive_sys::PllGates;
use oer_chips_esp32s31_ip_hp_sys_clkrst::{BootClocks, FlashClock};
use oer_chips_esp32s31_ip_lp_aon_clkrst::CpllDivider;
use oer_chips_esp32s31_ip_pmu::{ActivePower, BootPower, CurrentLimit, Plls, PsramSupplyLevel};
use oer_chips_esp32s31_pac::{
    dictionaries::{ClockGate, Reset},
    instances,
};
use oer_chips_family_boot::{
    Access, analog::FieldBus, clock::ActivePllPower, flash::FlashClockRegisters,
    psram::MemoryClockRegisters, wait::BoundedWait,
};
use oer_chips_family_registers_analog_i2c::FieldValue;
use oer_portable_bounded::bits::U32;
use oer_portable_clock::Clock;
use oer_portable_mmio::{Fixed, Placement};

use super::clock::MEMORY_PLL_IR_CAL_EXT_CAP;

/// The clock tree's boot devices, which the bootstrap lends to the CPU
/// clock driver one by one and to the family's flash and PSRAM sequences
/// as one owner.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BootClockTree<
    P: Placement = Fixed<{ instances::hp_sys_clkrst::BASE }>,
    Q: Placement = Fixed<{ instances::lp_aon_clkrst::BASE }>,
    R: Placement = Fixed<{ instances::hp_alive_sys::BASE }>,
    S: Placement = Fixed<{ instances::pmu::BASE }>,
> {
    /// The keeper's boot clock words.
    pub clocks: BootClocks<P>,
    /// The CPU PLL's divider pair.
    pub divider: CpllDivider<Q>,
    /// The PLLs' clock gates.
    pub gates: PllGates<R>,
    /// The PLLs' immediate ties and the PSRAM supply.
    pub power: BootPower<S>,
}

/// The crystal undivided, every gate open: the flash clock the take wants.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_mspi/esp32s31/include/hal/mspi_ll.h:256-265`
/// (`FLASH_CLK_SRC_SEL`: 0 XTAL, 1 BBPLL, 2 CPLL); stand read
/// `research/709-what-the-bootstrap-takes-over-2026-12-20.md` §PR 6 (the
/// ROM leaves 0 with divider 0 after a DIO/80-MHz header, all three
/// boards). It depends on no PLL: the ROM leaves it, and the vendor's
/// loader leaves the CPLL / 4, which the CPU clock's set-up calibrates
/// again.
const FLASH_START: FlashClock = FlashClock {
    system: ClockGate::Enabled,
    pll: ClockGate::Enabled,
    core: ClockGate::Enabled,
    source: U32::constant::<0>(),
    divider: 0,
};

/// The sweep's flash clock: the 480-MHz SPLL divided by four, 120 MHz, its
/// gates open.
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/flash/timing.rs:73-90`
/// (`set_flash_clock_120mhz`: source 1, divider field 3).
const FLASH_TUNING: FlashClock = FlashClock {
    system: ClockGate::Enabled,
    pll: ClockGate::Enabled,
    core: ClockGate::Enabled,
    source: U32::constant::<1>(),
    divider: 3,
};

/// The memory PLL's 25-MHz reference divider (divisor minus one).
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`.
const REFERENCE_25M_DIVIDER: u8 = 19;
/// The memory PLL's 50-MHz reference divider (divisor minus one).
///
/// SOURCE: esp-hal 1f646c5 `esp-hal/src/soc/esp32s31/clocks.rs:283-351`.
const REFERENCE_50M_DIVIDER: u8 = 9;

impl<P: Placement, Q: Placement, R: Placement, S: Placement> FlashClockRegisters
    for BootClockTree<P, Q, R, S>
{
    type Start = FlashClock;
    const START: FlashClock = FLASH_START;

    fn start_clock(&self, _: Access<'_>) -> FlashClock {
        self.clocks.flash_clock()
    }

    fn set_start_clock(&mut self, _: Access<'_>, start: FlashClock) {
        self.clocks.set_flash_clock(start);
    }

    type Saved = FlashClock;

    fn save_clock(&self, _: Access<'_>) -> FlashClock {
        self.clocks.flash_clock()
    }

    fn select_tuning_clock(&mut self, _: Access<'_>) {
        self.clocks.set_flash_clock(FLASH_TUNING);
    }

    fn restore_clock(&mut self, _: Access<'_>, saved: FlashClock) {
        self.clocks.set_flash_clock(saved);
    }
}

/// The memory PLL (MPLL), the PSRAM PHY's supply and the PSRAM
/// controller's clocks and reset.
///
/// SOURCE: ESP-IDF 4d80c1b2
/// `components/esp_hal_clock/esp32s31/include/hal/clk_tree_ll.h:200-208`
/// (`clk_ll_mpll_enable`: the gate tie, the power ties, the 500-MHz gate).
impl<P: Placement, Q: Placement, R: Placement, S: Placement> MemoryClockRegisters
    for BootClockTree<P, Q, R, S>
{
    type SupplyLevel = PsramSupplyLevel;
    type AnalogValue = FieldValue<Request>;

    fn open_controller_clock(&mut self, _: Access<'_>) {
        self.clocks.open_psram_bus_clock();
    }

    fn assert_controller_reset(&mut self, _: Access<'_>) {
        self.clocks.reset_psram_controller(Reset::Asserted);
    }

    fn release_controller_reset(&mut self, _: Access<'_>) {
        self.clocks.reset_psram_controller(Reset::Released);
    }

    fn select_memory_pll(&mut self, _: Access<'_>) {
        self.clocks.select_psram_memory_pll();
    }

    fn limit_supply_current(&mut self, _: Access<'_>, limited: bool) {
        self.power.limit_psram_supply_current(if limited {
            CurrentLimit::Limited
        } else {
            CurrentLimit::Unlimited
        });
    }

    fn set_supply_level(&mut self, _: Access<'_>, level: PsramSupplyLevel) {
        self.power.set_psram_supply_level(level);
    }

    fn enable_supply_detector(&mut self, _: Access<'_>) {
        self.power.enable_psram_supply_detector();
    }

    fn power_supply(&mut self, _: Access<'_>) {
        self.power.power_psram_supply();
    }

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

    fn set_memory_pll_references(&mut self, _: Access<'_>) {
        self.clocks
            .set_memory_pll_references(REFERENCE_25M_DIVIDER, REFERENCE_50M_DIVIDER);
    }

    fn power_memory_pll(&mut self, _: Access<'_>) {
        self.power.tie_memory_pll();
        self.gates.open_mpll_500m();
    }

    fn open_function_clock(&mut self, _: Access<'_>) {
        self.clocks.open_psram_function_clock();
    }
}

/// The PLLs' active-state power, as the family's PSRAM start keeps it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct ActivePlls<P: Placement = Fixed<{ instances::pmu::BASE }>>(pub ActivePower<Plls, P>);

impl<P: Placement> ActivePllPower for ActivePlls<P> {
    fn keep_memory_pll(&mut self, _: Access<'_>) {
        self.0.keep_memory_pll();
    }
}
