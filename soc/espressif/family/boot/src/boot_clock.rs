//! The boot's clock: the system timer's counter, read before the image has its time.

use oer_portable_time_contracts_clock::Clock;
use oer_soc_espressif_family_drivers_system_timer::{CounterLatch, LatchStuck, check, read};

use crate::wait::{Boot, BootInstant};

/// The boot's time over an owned latch of the system timer, from the counter's own zero.
pub struct BootClock<L, const TICKS_PER_MICROSECOND: u64>(L);

impl<L: CounterLatch, const TICKS_PER_MICROSECOND: u64> BootClock<L, TICKS_PER_MICROSECOND> {
    /// The initial bounded latch check, before a `BootDeadline` can be started.
    /// The owner calls this after opening the timer clock.
    ///
    /// # Errors
    /// [`LatchStuck`] when all settle polls see an invalid latch.
    pub fn start_initial_latch_check(latch: L) -> Result<Self, LatchStuck> {
        const {
            if TICKS_PER_MICROSECOND == 0 {
                panic!("a timer has nonzero tick frequency");
            }
        }
        check(&latch)?;
        Ok(Self(latch))
    }

    /// Transfer the same latch to the next time owner, without another check.
    pub fn into_counter(self) -> L {
        self.0
    }
}

impl<L: CounterLatch, const TICKS_PER_MICROSECOND: u64> Clock<Boot>
    for BootClock<L, TICKS_PER_MICROSECOND>
{
    fn now(&self) -> BootInstant {
        let divisor = const {
            match core::num::NonZeroU64::new(TICKS_PER_MICROSECOND) {
                Some(divisor) => divisor,
                None => panic!("a timer has nonzero tick frequency"),
            }
        };
        let ticks = read(&self.0).unwrap_or_else(|unverified| unverified.floor);
        BootInstant::from_micros(ticks / divisor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;
    use oer_soc_espressif_family_drivers_system_timer::LATCH_SETTLE_POLLS;

    /// A latch of a counter that stands, valid from its poll `valid_at` on until `polls`
    /// of them were asked.
    struct Latch {
        ticks: u32,
        valid_at: u32,
        valid_for: u32,
        strobes: Cell<u32>,
        polls: Cell<u32>,
    }

    impl Latch {
        const fn new(ticks: u32, valid_at: u32, valid_for: u32) -> Self {
            Self {
                ticks,
                valid_at,
                valid_for,
                strobes: Cell::new(0),
                polls: Cell::new(0),
            }
        }
    }

    impl CounterLatch for &Latch {
        fn update(&self) {
            self.strobes.set(self.strobes.get() + 1);
        }
        fn valid(&self) -> bool {
            let poll = self.polls.get() + 1;
            self.polls.set(poll);
            poll >= self.valid_at && poll - self.valid_at < self.valid_for
        }
        fn high(&self) -> u32 {
            0
        }
        fn low(&self) -> u32 {
            self.ticks
        }
    }

    #[test]
    fn the_named_pre_deadline_start_checks_exactly_the_settle_bound() {
        for (valid_at, succeeds) in [
            (1, true),
            (LATCH_SETTLE_POLLS, true),
            (LATCH_SETTLE_POLLS + 1, false),
        ] {
            let latch = Latch::new(0, valid_at, u32::MAX);
            let started = BootClock::<_, 16>::start_initial_latch_check(&latch);
            assert_eq!(started.is_ok(), succeeds);
            assert_eq!(latch.strobes.get(), 1);
            assert_eq!(latch.polls.get(), valid_at.min(LATCH_SETTLE_POLLS));
            if let Ok(clock) = started {
                let _counter = clock.into_counter();
                assert_eq!(latch.strobes.get(), 1, "handoff does not relatch");
            }
        }
    }

    #[test]
    fn the_boot_s_time_is_the_counter_s_and_its_floor_where_no_read_is_verified() {
        // Valid for the check alone, or for good: the counter's 1 600 ticks at 16 a
        // microsecond either way.
        for valid_for in [1, u32::MAX] {
            let latch = Latch::new(1_600, 1, valid_for);
            let clock = BootClock::<_, 16>::start_initial_latch_check(&latch).expect("settles");
            assert_eq!(clock.now(), BootInstant::from_micros(100));
        }
    }
}
