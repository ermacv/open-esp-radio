use core::cell::Cell;

use super::*;
use crate::Rate;

/// A latch of a counter that goes on by `step` at each strobe.
struct Clock {
    count: Cell<u64>,
    step: u64,
}

impl CounterLatch for Clock {
    const RATE: Rate = Rate::constant::<16>();
    fn update(&self) {
        self.count.set(self.count.get() + self.step);
    }
    fn valid(&self) -> bool {
        true
    }
    fn high(&self) -> u32 {
        u32::try_from(self.count.get() >> 32).unwrap()
    }
    fn low(&self) -> u32 {
        u32::try_from(self.count.get() & u64::from(u32::MAX)).unwrap()
    }
}

#[derive(Default)]
struct Target(Option<u64>);

impl AlarmTarget for Target {
    fn load(&mut self, at: Count) {
        self.0 = Some(at.count());
    }
}

/// The counter is read after the load: what passed meanwhile, and what is so near that the
/// load may come too late, is due.
#[test]
fn a_target_is_due_unless_it_lies_well_ahead_of_the_counter_read_behind_its_load() {
    let clock = Clock {
        count: Cell::new(1_000),
        step: 100,
    };
    for (at, loaded) in [
        (500, Loaded::Due),
        (1_099, Loaded::Due),
        (1_100, Loaded::Due),
        (1_115, Loaded::Due),
        (1_116, Loaded::Ahead),
        (u64::from(u32::MAX) + 5, Loaded::Ahead),
    ] {
        clock.count.set(1_000);
        let mut target = Target::default();
        assert_eq!(arm(&mut target, &clock, Count::new(at)), loaded, "{at}");
        assert_eq!(
            target.0,
            Some(at),
            "a due one is loaded too: its alarm is harmless"
        );
    }
}

#[test]
fn no_target_is_one_that_the_counter_reaches_in_years() {
    let clock = Clock {
        count: Cell::new(7),
        step: 0,
    };
    let mut target = Target::default();
    silence(&mut target, &clock);
    let year = 365 * 24 * 3_600 * 16_000_000_u64;
    let ahead = target.0.unwrap() - 7;
    assert!((2 * year..1 << 51).contains(&ahead));
}
