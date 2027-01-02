//! The time that the PSRAM has no clock, under this program, which runs from it ([`Psram::unclocked`]): the
//! driver's level ([`Unclocked`]) with what it stands on, and the code inside it.

use oer_ip_espressif_i2c_ana_mst_block::{Master, registers::clocks as master};
use oer_portable_machine_mmio::{RegisterOwner as _, StandsOn};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{CounterRate, DomainInstant, Duration};
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_drivers_cache::{self as cache, CORE_0, L1Cache};
use oer_soc_espressif_esp32s31_drivers_psram::{
    self as psram, MemoryPllAnalog, PsramDevices, PsramStartFailure, Unclocked, WayBack,
};
use oer_soc_espressif_esp32s31_hal::system::{
    boot::{self, BootClockTree, PsramParts},
    radio_parts::RadioParts,
};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_mem_block::Placed as MasterPlaced;
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::CPLL;
use oer_soc_espressif_esp32s31_ip_modem_lpcon_block::{self as lpcon, ClockGate, LowPowerGates};
use oer_soc_espressif_esp32s31_ip_modem_syscon_block::{
    self as syscon, ClkI2cMstSel160m, ModemGates,
};
use oer_soc_espressif_esp32s31_ip_pmu_block::ActivePower;
use oer_soc_espressif_family_boot::wait::{Boot, BootBudget, BootDeadline};

/// The time of what runs without the PSRAM: the hart's cycles since `begun`, at the CPU PLL's rate, the
/// fastest that the harts have here. On the crystal a wait by it is longer and never shorter. The system timer's code
/// lies in the PSRAM.
pub struct Cycles {
    begun: Reading<HartCycles>,
}

const MICROSECOND: Ticks<HartCycles> = CounterRate::new(CPLL).micro_up();

impl Clock<Boot> for Cycles {
    #[inline(always)]
    fn now(&self) -> DomainInstant<Boot> {
        let passed = oer_portable_machine_riscv::cycle32().since(self.begun);
        DomainInstant::from_micros(passed.whole(MICROSECOND).map_or(0, u64::from))
    }
}

/// How the clocks come back.
const BACK: WayBack = WayBack {
    values: MemoryPllAnalog {
        capacitor: boot::MEMORY_PLL_IR_CAL_EXT_CAP,
        enable: boot::MEMORY_PLL_IR_CAL_ENX_CAP_SET,
        reference: boot::MEMORY_PLL_DHREF,
        disable: boot::MEMORY_PLL_IR_CAL_ENX_CAP_CLEAR,
    },
    waits: psram::waits(cache::SYNC),
    // Above every wait of one try, and far below the watchdog, which nothing feeds meanwhile.
    budget: match BootBudget::below(Duration::from_millis(50), Duration::from_secs(1)) {
        Some(budget) => budget,
        None => panic!("the budget is below its watchdog"),
    },
};

/// The modem's register bus is open as the loader left it: the radio that closes it is at rest in its
/// parts.
struct LeftOpen;

impl StandsOn<lpcon::clocks::Bus, LeftOpen> for lpcon::Placed {}
impl StandsOn<syscon::clocks::Bus, LeftOpen> for syscon::Placed {}

/// The analog master's clock is on: [`AnalogMasterOn`] has it on.
struct Clocked;

impl StandsOn<master::Master, Clocked> for MasterPlaced {}

/// The analog master's clock, on; its end switches it off. The HAL's own of the bootstrap is made of the
/// same two words, which a program has among its radio's.
struct AnalogMasterOn<'a>(&'a mut RadioClocks);

type RadioClocks = oer_soc_espressif_esp32s31_hal::system::radio_parts::RadioClockPeripherals;

impl<'a> AnalogMasterOn<'a> {
    fn of(clocks: &'a mut RadioClocks) -> Self {
        LowPowerGates::new(clocks.modem_lpcon_chip_clocks.opened(&LeftOpen))
            .set_analog_master(ClockGate::Enabled);
        ModemGates::new(clocks.modem_syscon_clocks.opened(&LeftOpen))
            .select_analog_master_source(ClkI2cMstSel160m::I2cMst160m);
        Self(clocks)
    }
}

impl Drop for AnalogMasterOn<'_> {
    fn drop(&mut self) {
        ModemGates::new(self.0.modem_syscon_clocks.opened(&LeftOpen))
            .select_analog_master_source(ClkI2cMstSel160m::Default);
        LowPowerGates::new(self.0.modem_lpcon_chip_clocks.opened(&LeftOpen))
            .set_analog_master(ClockGate::Disabled);
    }
}

/// The PSRAM's devices as the chip gives them, and the owner of its window, by which nothing is mapped while the
/// program runs.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Psram(PsramParts);

impl Psram {
    pub const fn of(parts: PsramParts) -> Self {
        Self(parts)
    }

    /// Run `inside` while the PSRAM has no clock ([`Unclocked`]), on hart 0, with its interrupts masked
    /// and its instruction fetch over the cache shut. The PSRAM keeps what it holds.
    ///
    /// Nobody runs from the tree, whose shares came back for it, but its 160 MHz reference is open: the
    /// analog bus, which sets the memory PLL, runs from it. The radio is at rest in its parts. Hart 1 runs nothing of the PSRAM's: the
    /// caller sees to that.
    ///
    /// All of this runs from the SRAM, `inside` with it: the build moves what it calls there, and refuses an
    /// image that calls this on a stack in the PSRAM. What `inside` is lent has to lie in the SRAM too: no
    /// check sees a read through a pointer.
    ///
    /// # Errors
    /// The cache or the PSRAM's controller was not quiet in time: `inside` did not run, and the PSRAM has
    /// its clocks.
    #[oer_portable_memory_uncached::uncached]
    pub fn unclocked<R>(
        &mut self,
        tree: &mut BootClockTree,
        radio: &mut RadioParts,
        caches: &mut L1Cache,
        inside: impl FnOnce(&Cycles) -> R,
    ) -> Result<R, PsramStartFailure> {
        oer_portable_machine_riscv::interrupt_free(|| {
            let clock = Cycles {
                begun: oer_portable_machine_riscv::cycle32(),
            };
            let on = AnalogMasterOn::of(&mut radio.radio_clocks);
            let quiet = {
                let deadline = BootDeadline::start(&clock, BACK.budget);
                cache::suspend(
                    caches.instruction_cache::<CORE_0>(),
                    &cache::SUSPEND,
                    &deadline,
                )?
            };
            let mut active = ActivePower::new(radio.radio_phy.pmu_active_ck_power.lent());
            let bus = radio.analog_bus.i2c_ana_mst.lent(&Clocked);
            let devices = PsramDevices {
                clocks: &mut tree.clocks,
                clock: &mut self.0.clock,
                power: &mut tree.power,
                gates: &mut tree.gates,
                divider: &mut tree.memory_divider,
                analog: Master::new(bus),
                active: &mut active,
                controller: &mut self.0.controller,
                port: &mut self.0.port,
                pads: &mut self.0.pads,
            };
            let unclocked = Unclocked::of(devices, &quiet, BACK, &clock)?;
            let value = inside(&clock);
            // The PSRAM's clocks, then the fetch over the cache, then the analog bus's clock.
            drop(unclocked);
            drop(quiet);
            drop(on);
            Ok(value)
        })
    }
}
