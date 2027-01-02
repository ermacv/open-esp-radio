//! The flash taken to the crystal by its driver's own take, from SRAM.
//!
//! The runtime's code lies in the PSRAM, behind the instruction cache that the take suspends, so all of
//! it runs from SRAM ([`rest`]). The driver finds the words of the tuned timing, resets the controllers and
//! writes its one set-up and the crystal's clock, as at every start before the tuning. The way
//! back to the tuned clock is the bootstrap's alone, which sweeps the timings.

use oer_ip_espressif_spi_mem_c_block::FlashController;
use oer_ip_espressif_spi1_mem_c_block::FlashCommandPort;
use oer_portable_machine_riscv::HartCycles;
use oer_portable_time_contracts_clock::Clock;
use oer_portable_time_values::{CounterRate, Deadlines, DomainInstant, Duration};
use oer_portable_values_counter::{Reading, Ticks};
use oer_soc_espressif_esp32s31_drivers_cache::{self as cache, CORE_0, L1Cache};
use oer_soc_espressif_esp32s31_drivers_flash::{Flash, Found, IDLE_WAIT};
use oer_soc_espressif_esp32s31_hal::system::root::FlashParts;
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::CPLL;
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline};

/// The time of the take's waits: the hart's cycles since `begun`, at the CPU PLL's rate, which the harts
/// have here. The system timer's code lies in the PSRAM.
struct Cycles {
    begun: Reading<HartCycles>,
}

#[derive(Debug)]
enum SinceBegun {}

impl Deadlines for SinceBegun {}

const MICROSECOND: Ticks<HartCycles> = CounterRate::new(CPLL).micro_up();

impl Clock<SinceBegun> for Cycles {
    #[inline(always)]
    fn now(&self) -> DomainInstant<SinceBegun> {
        let passed = oer_portable_machine_riscv::cycle32().since(self.begun);
        DomainInstant::from_micros(passed.whole(MICROSECOND).map_or(0, u64::from))
    }
}

/// Above each wait of the take, far below the watchdog, which nothing feeds meanwhile.
const BUDGET: BootBudget = const {
    match BootBudget::below(Duration::from_millis(100), Duration::from_secs(1)) {
        Some(budget) => budget,
        None => panic!("the budget is below its watchdog"),
    }
};

/// The flash's driver of its parts, which it keeps: a block gives no part back.
pub fn driver(parts: FlashParts) -> Flash {
    Flash::new(
        FlashController::new(parts.cache_side),
        FlashCommandPort::new(parts.command_port),
        parts.clock,
    )
}

/// The flash on the crystal: none if a wait of the take ran out. Another call finds it so and writes
/// nothing.
#[oer_portable_memory_uncached::uncached]
pub fn rest(flash: &mut Flash, caches: &mut L1Cache) -> Option<()> {
    oer_portable_machine_riscv::interrupt_free(|| {
        let clock = Cycles {
            begun: oer_portable_machine_riscv::cycle32(),
        };
        let deadline = BootDeadline::start(&clock, BUDGET);
        match flash.compare() {
            Found::AsWanted(_) => Some(()),
            Found::Differs(difference) => {
                let suspended = cache::suspend(
                    caches.instruction_cache::<CORE_0>(),
                    &cache::SUSPEND,
                    &deadline,
                )
                .ok()?;
                difference
                    .set_up(&suspended, IDLE_WAIT, &deadline)
                    .ok()
                    .map(|_| ())
            }
        }
    })
}
