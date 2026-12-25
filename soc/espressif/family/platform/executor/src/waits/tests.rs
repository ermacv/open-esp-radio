extern crate std;

use core::cell::Cell;
use std::{vec, vec::Vec};

use super::*;
use oer_soc_espressif_family_drivers_system_timer::Rate;

/// The tasks whose deadline has come by `now`, in their order.
fn due(waits: &Waits, now: u64) -> Vec<u8> {
    let mut due = Vec::new();
    waits.take_due(Count::new(now), |index| due.push(index.to_u8()));
    due
}

#[test]
fn a_task_is_woken_once_at_the_earliest_deadline_it_asked_for() {
    let waits = Waits::new();
    assert_eq!(waits.earliest(), None);
    waits.wake_at(TaskIndex::constant::<0>(), Count::new(200));
    waits.wake_at(TaskIndex::constant::<1>(), Count::new(110));
    waits.wake_at(TaskIndex::constant::<2>(), Count::new(120));
    waits.wake_at(TaskIndex::constant::<0>(), Count::new(300));
    assert_eq!(waits.earliest(), Some(Count::new(110)));
    assert_eq!(due(&waits, 109), []);
    assert_eq!(due(&waits, 120), [1, 2], "at its deadline, not after it");
    assert_eq!(waits.earliest(), Some(Count::new(200)), "not the later one");
    waits.wake_at(TaskIndex::constant::<1>(), Count::new(150));
    assert_eq!(due(&waits, 1_000), [0, 1]);
    assert_eq!(
        (waits.earliest(), due(&waits, u64::MAX - 1)),
        (None, vec![])
    );
}

/// A counter that stands where the test puts it, `lag` further at each strobe. It never
/// verifies a read where it is `torn`.
struct Counter {
    at: Cell<u64>,
    lag: u64,
    torn: Cell<bool>,
}

impl Counter {
    fn at(at: u64) -> Self {
        Self {
            at: Cell::new(at),
            lag: 0,
            torn: Cell::new(false),
        }
    }
}

impl CounterLatch for Counter {
    const RATE: Rate = Rate::constant::<16>();
    fn update(&self) {
        self.at.set(self.at.get() + self.lag);
    }
    fn valid(&self) -> bool {
        !self.torn.get()
    }
    fn high(&self) -> u32 {
        0
    }
    fn low(&self) -> u32 {
        u32::try_from(self.at.get()).unwrap()
    }
}

/// The targets a comparator was given.
#[derive(Default)]
struct Loads(Vec<u64>);

impl AlarmTarget for Loads {
    fn load(&mut self, at: Count) {
        self.0.push(at.count());
    }
}

#[test]
fn a_deadline_is_loaded_once_for_as_long_as_it_is_the_earliest() {
    let (waits, counter) = (Waits::new(), Counter::at(100));
    let (mut held, mut loads) = (Held::Far, Loads::default());
    assert_eq!(held.settle(&waits, &mut loads, &counter), Settled::Kept);
    let ahead = |at| Settled::Loaded(Count::new(at), Loaded::Ahead);
    waits.wake_at(TaskIndex::constant::<0>(), Count::new(500));
    assert_eq!(held.settle(&waits, &mut loads, &counter), ahead(500));
    waits.wake_at(TaskIndex::constant::<1>(), Count::new(700));
    assert_eq!(held.settle(&waits, &mut loads, &counter), Settled::Kept);
    waits.wake_at(TaskIndex::constant::<1>(), Count::new(300));
    assert_eq!(held.settle(&waits, &mut loads, &counter), ahead(300));
    assert_eq!(due(&waits, 300), [1]);
    assert_eq!(held.settle(&waits, &mut loads, &counter), ahead(500));
    assert_eq!(due(&waits, 500), [0]);
    let silenced = held.settle(&waits, &mut loads, &counter);
    assert_eq!((silenced, silenced.sleeps()), (Settled::Silenced, true));
    assert_eq!(held.settle(&waits, &mut loads, &counter), Settled::Kept);
    assert_eq!(loads.0[..3], [500, 300, 500]);
    assert!(
        loads.0.len() == 4 && loads.0[3] > 1 << 49,
        "one out of reach"
    );
}

/// The counter reached the deadline while it was loaded, or is so near that its alarm may
/// not come. The executor does not sleep, and until the counter is there it loads again.
#[test]
fn a_deadline_that_came_under_its_load_is_not_slept_on_and_is_loaded_again() {
    let (waits, mut counter) = (Waits::new(), Counter::at(100));
    counter.lag = 1;
    let (mut held, mut loads) = (Held::Far, Loads::default());
    waits.wake_at(TaskIndex::constant::<0>(), Count::new(110));
    for _ in 0..2 {
        let settled = held.settle(&waits, &mut loads, &counter);
        assert_eq!(settled, Settled::Loaded(Count::new(110), Loaded::Due));
        assert!(!settled.sleeps());
        assert_eq!(due(&waits, counter.at.get()), [], "not there yet");
    }
    assert_eq!(loads.0, [110, 110]);
}

/// The alarm came, and the round's read of the counter ended unverified, on a floor below the
/// deadline: nothing is due, and the deadline is the one loaded. It is loaded again, or
/// nobody would wake its task.
#[test]
fn a_deadline_whose_alarm_came_on_an_unverified_read_is_loaded_again() {
    let (waits, counter) = (Waits::new(), Counter::at(100));
    let (mut held, mut loads) = (Held::Far, Loads::default());
    waits.wake_at(TaskIndex::constant::<0>(), Count::new(500));
    let ahead = Settled::Loaded(Count::new(500), Loaded::Ahead);
    assert_eq!(held.settle(&waits, &mut loads, &counter), ahead);
    // The counter is there, and what the round reads is a floor from before.
    counter.at.set(480);
    counter.torn.set(true);
    held.came();
    let now = oer_soc_espressif_family_drivers_system_timer::count(&counter);
    assert_eq!(due(&waits, now.count()), []);
    counter.torn.set(false);
    assert_eq!(held.settle(&waits, &mut loads, &counter), ahead);
    assert_eq!(loads.0, [500, 500]);
}

#[test]
fn a_cleared_place_is_as_a_new_one() {
    let waits = Waits::new();
    waits.wake_at(TaskIndex::constant::<0>(), Count::new(200));
    waits.wake_at(TaskIndex::constant::<3>(), Count::new(300));
    waits.clear();
    assert_eq!(waits.earliest(), None);
    assert_eq!(due(&waits, 1_000), []);
}
