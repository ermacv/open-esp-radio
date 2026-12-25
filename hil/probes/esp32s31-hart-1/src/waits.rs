//! Both harts wait for instants drawn at random, the same on each, so that both load a
//! comparator at one moment again and again, and many loads fall on what has just passed.

use core::array::from_fn;

use oer_hil_services_hart_1::{LATE_MICROS, NEXT_MICROS, Together, Wait, WaitsBy};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::{Duration, Instant};

use crate::harts::micros;

/// One of a hart's waiters: the instant it waits for, and how many come after it.
struct Waiter {
    at: Instant,
    draws: Draws,
    left: u32,
}

impl Waiter {
    /// The next instant, counted from the last.
    fn next(&mut self) {
        self.at = self.at.saturating_add(self.draws.next_time());
        self.left = self.left.saturating_sub(1);
    }
}

/// Wait as `asked`, the first instants counted from `from`: for the earliest of all the
/// waiters' each time, as an executor does for its tasks'.
pub async fn wait(timer: &impl Timer, asked: Wait, from: Instant) -> WaitsBy {
    let mut waiters: [Waiter; 8] = from_fn(|waiter| {
        let mut waiter = Waiter {
            at: from,
            draws: Draws::of(asked.seed, waiter),
            left: asked.rounds.saturating_add(1),
        };
        waiter.next();
        waiter
    });
    let waiters = match asked.together {
        Together::One => waiters.first_chunk_mut::<1>().map(<[_; 1]>::as_mut_slice),
        Together::Eight => Some(waiters.as_mut_slice()),
    }
    .unwrap_or_default();
    let mut seen = WaitsBy {
        waits: 0,
        early: 0,
        late: 0,
        latest_micros: 0,
    };
    while let Some(waiter) = waiters
        .iter_mut()
        .filter(|waiter| waiter.left > 0)
        .min_by_key(|waiter| waiter.at)
    {
        timer.wait_until(waiter.at).await;
        let now = timer.now();
        let late = micros(now.saturating_duration_since(waiter.at));
        seen.waits = seen.waits.wrapping_add(1);
        seen.early = seen.early.wrapping_add(u32::from(now < waiter.at));
        seen.late = seen.late.wrapping_add(u32::from(late >= LATE_MICROS));
        seen.latest_micros = seen.latest_micros.max(late);
        waiter.next();
    }
    seen
}

/// A waiter's numbers: a xorshift of 32 bits (G. Marsaglia, "Xorshift RNGs", 2003, the
/// triple 13, 17, 5), which is never zero.
struct Draws(u32);

impl Draws {
    fn of(seed: u32, waiter: usize) -> Self {
        let mut draws = Self(seed | 1);
        for _ in 0..waiter.wrapping_mul(16) {
            draws.next();
        }
        draws
    }

    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// From the least of [`NEXT_MICROS`] to its most.
    fn next_time(&mut self) -> Duration {
        let (least, most) = (*NEXT_MICROS.start(), *NEXT_MICROS.end());
        let span = most.saturating_sub(least).saturating_add(1);
        let over = self.next().checked_rem(span).unwrap_or(0);
        Duration::from_micros(u64::from(least.saturating_add(over)))
    }
}
