//! A device's wait: its own start, over a counter that jumps as a
//! preemption makes it.

use core::cell::Cell;

use oer_portable_time_values::Duration;

use super::{Ask, Settle, SettleCounter, SettleLimit, Unsettled, Wait, hold, settle};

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
    type Counter = Self;
    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        oer_portable_values_counter::Ticks::new(limit.micros())
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        let sample = self.samples.get().wrapping_add(1);
        self.samples.set(sample);
        let step = if sample == self.at { 100 } else { 1 };
        self.now.set(self.now.get().wrapping_add(step));
        oer_portable_values_counter::Reading::new(self.now.get())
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

/// A counter that keeps what each wait asked of it.
#[derive(Default)]
struct Told {
    asked: Cell<Option<Ask>>,
    begun: Cell<u32>,
    now: Cell<u32>,
}

impl SettleCounter for Told {
    type Counter = Self;
    fn begin(&self, ask: Ask) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.asked.set(Some(ask));
        self.begun.set(self.begun.get() + 1);
        self.cycles(ask.limit())
    }
    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        oer_portable_values_counter::Ticks::new(limit.micros())
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        self.now.set(self.now.get() + 1);
        oer_portable_values_counter::Reading::new(self.now.get())
    }
}

/// Each wait tells its counter once what it asks, a lent one's owner too; a
/// conversion tells it nothing.
#[test]
fn a_wait_tells_its_counter_once_whether_it_holds_or_polls() {
    let counter = Told::default();
    let waits: [(&dyn Fn(), Ask); 3] = [
        (&|| hold(Settle::new(LIMIT, &counter)), Ask::Hold(LIMIT)),
        (
            &|| assert_eq!(settle(Settle::new(LIMIT, &&counter), || Some(1)), Ok(1)),
            Ask::Poll(LIMIT),
        ),
        (
            &|| assert_eq!(Settle::new(LIMIT, &counter).until_idle(|| true), Ok(())),
            Ask::Poll(LIMIT),
        ),
    ];
    for (at, (wait, ask)) in (1..).zip(waits) {
        wait();
        assert_eq!((counter.asked.get(), counter.begun.get()), (Some(ask), at));
    }
    let _ = counter.cycles(LIMIT);
    assert_eq!(counter.begun.get(), 3);
}
