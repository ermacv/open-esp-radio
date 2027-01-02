#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

//! The chip asleep and back ([`sleep`]), under a program that runs from the PSRAM. See the README.

use core::num::NonZeroU8;

use oer_portable_time_values::{CounterRate, Duration};
#[cfg(target_arch = "riscv32")]
use oer_portable_values_bounded::bits::U32;
#[cfg(target_arch = "riscv32")]
use oer_portable_values_counter::Hertz;
use oer_portable_values_counter::Ticks;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_esp32s31_drivers_lp_clocks::slow::{CountedCycles, Profile};
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_esp32s31_hal::clock_sources::XTAL;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_boot::wait::BootWait;
use oer_soc_espressif_family_boot::wait::{BootBudget, Tries};
use oer_soc_espressif_family_drivers_pmu::sleep::{Counts, SlowClock};

#[cfg(target_arch = "riscv32")]
mod operation;
#[cfg(target_arch = "riscv32")]
mod psram;
#[cfg(test)]
mod tests;

#[cfg(target_arch = "riscv32")]
pub use operation::{Asked, Ended, Failure, Lost, Owners, sleep};
#[cfg(target_arch = "riscv32")]
pub use psram::{Cycles, Lent, Psram};

/// How each level is brought back: three times at the most, each within 50 ms, which is above every wait of one try. The
/// PSRAM's are counted by the hart's cycles at its PLL's rate, and the harts stand on the crystal then, eight times
/// slower: its three last 1.2 s at the most. All of them together lie below the watchdog's nine seconds, which nobody
/// feeds meanwhile.
pub const TRIES: Tries = Tries {
    times: NonZeroU8::MIN.saturating_add(2),
    each: match BootBudget::below(Duration::from_millis(50), Duration::from_secs(1)) {
        Some(budget) => budget,
        None => panic!("the budget is below its watchdog"),
    },
};

/// The slow clock's measure ahead of each sleep: 32 of its cycles against the crystal, 0.24 ms. One step of the
/// crystal's count is then 0.011 % of the rate, a tenth of a millisecond in a slept second. The vendor takes ten cycles
/// (0.036 %); the bootstrap's 1024 would cost 7 ms, most of a sleep of ten.
///
/// The counter gives up after 1024 cycles of the crystal for each, 0.82 ms, and each wait is past that. The waits for a field too narrow refuse a rate
/// above 566 kHz by themselves; the highest here is the oscillator's own, as at the bootstrap.
///
/// SOURCE: ESP-IDF b30ad8ba `components/esp_sleep/sleep_modes.c:152,815` (`RTC_CLK_SRC_CAL_CYCLES`);
/// HW_S31_SLEPT_TIME_GIVEN_BACK_20270102 (what a rate of the start costs); HW_S31_SLEEP_KEEPS_THE_TIME_20270102.
#[cfg(target_arch = "riscv32")]
const SLOW_CLOCK: Profile = Profile::new(
    XTAL,
    CountedCycles(U32::constant::<32>()),
    Hertz::constant::<600_000>(),
    const {
        match BootWait::new("sleep-rc-slow-end-periodic", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero bound"),
        }
    },
    const {
        match BootWait::new("sleep-rc-slow-runs", Duration::from_micros(236)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero bound"),
        }
    },
    const {
        match BootWait::new("sleep-rc-slow-count", Duration::from_millis(1)) {
            Ok(wait) => wait,
            Err(_) => panic!("nonzero bound"),
        }
    },
);

/// The time that the system timer missed: of `passed` steps of the slow clock, which runs through a sleep, it counted
/// `counted`. Rounded down, and the step that may have been under way at both readings is not counted.
pub fn missed(rate: CounterRate<SlowClock>, passed: Counts, counted: Duration) -> Duration {
    let passed = rate.time_down(passed.saturating_sub(Ticks::new(1)));
    Duration::from_micros(passed.as_micros().saturating_sub(counted.as_micros()))
}
