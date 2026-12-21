//! The interim implementation of the family's boot trait over the clock
//! tree's ip devices, which the family's flash sequence still takes. It
//! goes with the slice of tasks/711 that moves that sequence into a chip
//! driver: [`BootClockTree`]'s `FlashClockRegisters`.
//!
//! Each method is one atom of a device, or two in the order the trait's
//! sequence wrote them before; no method decides.

use oer_chips_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_chips_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, FlashClock};
use oer_chips_esp32s31_ip_lp_aon_clkrst_block::CpllDivider;
use oer_chips_esp32s31_ip_pmu_block::BootPower;
use oer_chips_esp32s31_pac::{dictionaries::ClockGate, instances};
use oer_chips_family_boot::{Access, flash::FlashClockRegisters};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::{Fixed, Placement};

/// The clock tree's boot devices, which the bootstrap lends to the CPU
/// clock's and the PSRAM's drivers one by one and to the family's flash
/// sequence as one owner.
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
