#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

//! The chip asleep and back ([`sleep`]), under a program that runs from the PSRAM. See the README.

use core::num::NonZeroU8;

use oer_portable_time_values::{CounterRate, Duration};
use oer_portable_values_counter::Ticks;
use oer_soc_espressif_family_boot::wait::{BootBudget, Tries};
use oer_soc_espressif_family_drivers_pmu::sleep::{Counts, SlowClock};

#[cfg(target_arch = "riscv32")]
mod operation;
#[cfg(target_arch = "riscv32")]
mod psram;
#[cfg(test)]
mod tests;

#[cfg(target_arch = "riscv32")]
pub use operation::{Asked, Ended, Failure, Lost, Owners, Sleeper, sleep};
#[cfg(target_arch = "riscv32")]
pub use psram::{Cycles, Lent, Psram};

/// How each level is brought back: three times at the most, each within 50 ms, which is above every wait of one try. All
/// of them together lie far below the watchdog, which nobody feeds meanwhile.
pub const TRIES: Tries = Tries {
    times: NonZeroU8::MIN.saturating_add(2),
    each: match BootBudget::below(Duration::from_millis(50), Duration::from_secs(1)) {
        Some(budget) => budget,
        None => panic!("the budget is below its watchdog"),
    },
};

/// The time that the system timer missed: of `passed` steps of the slow clock, which runs through a sleep, it counted
/// `counted`. Rounded down, and the step that may have been under way at both readings is not counted.
pub fn missed(rate: CounterRate<SlowClock>, passed: Counts, counted: Duration) -> Duration {
    let passed = rate.time_down(passed.saturating_sub(Ticks::new(1)));
    Duration::from_micros(passed.as_micros().saturating_sub(counted.as_micros()))
}
