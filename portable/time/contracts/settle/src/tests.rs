//! A device's wait: its own start, over a counter that jumps as a
//! preemption makes it.

use core::cell::Cell;

use oer_portable_time_values::Duration;

use super::{Settle, SettleCounter, SettleLimit, Unsettled, Wait};

/// The observation settle's limit, 20 µs.
const LIMIT: SettleLimit = match SettleLimit::new(Duration::from_micros(20)) {
    Some(limit) => limit,
    None => panic!("the observation settle limit is within the settle bound"),
};

/// A counter a cycle a microsecond that moves a microsecond at each sample
/// and 100 µs at its `at`th sample (from one); `at` zero never jumps.
#[derive(Default)]
struct Jumping {
    at: u32,
    samples: Cell<u32>,
    now: Cell<u32>,
}

impl Jumping {
    const fn at(at: u32) -> Self {
        Self {
            at,
            samples: Cell::new(0),
            now: Cell::new(0),
        }
    }

    fn settle(&self) -> Settle<'_, Self> {
        Settle::new(LIMIT, self)
    }
}

impl SettleCounter for Jumping {
    fn cycles(&self, limit: SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        let sample = self.samples.get().wrapping_add(1);
        self.samples.set(sample);
        let step = if sample == self.at { 100 } else { 1 };
        self.now.set(self.now.get().wrapping_add(step));
        self.now.get()
    }
}

#[test]
fn a_wait_after_a_jump_counts_its_limit_from_its_own_start() {
    // Two waits on one settle; the counter jumps at each sample in turn.
    // Each wait's hardware answers at its first attempt, so each ends done
    // wherever the jump lies: a wait is not spent by another's time.
    let reference = Jumping::default();
    let ends = |counter: &Jumping| {
        let settle = counter.settle();
        (settle.until_idle(|| true), settle.until_idle(|| true))
    };
    assert_eq!(ends(&reference), (Ok(()), Ok(())));
    for at in 1..=reference.samples.get() {
        assert_eq!(ends(&Jumping::at(at)), (Ok(()), Ok(())), "{at}");
    }
}

#[test]
fn a_wait_ends_in_a_fault_only_when_a_sample_its_limit_after_its_start_is_busy() {
    // Busy at every sample: the wait's samples run until one is taken at
    // least 20 µs after its start, and that one ends it.
    let counter = Jumping::default();
    let mut attempts = 0;
    assert_eq!(
        counter.settle().until_idle(|| {
            attempts += 1;
            false
        }),
        Err(Unsettled)
    );
    assert_eq!(attempts, 20);
    // The same after a jump at the wait's second sample: its attempt there
    // is the last one.
    let counter = Jumping::at(2);
    let mut attempts = 0;
    assert_eq!(
        counter.settle().until_idle(|| {
            attempts += 1;
            false
        }),
        Err(Unsettled)
    );
    assert_eq!(attempts, 1);
}
