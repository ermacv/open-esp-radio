//! Each hart's time in its thread-mode executor's wait for an interrupt,
//! and its wakes: an account the wait's two edges keep, read at a window's
//! two ends. It costs two reads of the executor's clock and three stores a
//! wake, and nothing a poll or a frame; only a build of the `cpu-load`
//! instrumentation class keeps it (`oer_cpu_load`).
//!
//! One writer a hart, its thread mode with interrupts masked around the
//! wait, and one reader, on the same hart: the reader never runs inside the
//! write, so the words need no sequence.

use core::sync::atomic::{AtomicU32, Ordering};

use oer_portable_time_values::Duration;

/// A hart's idle account at one read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IdleReading {
    /// The time in the wait since boot.
    pub idle: Duration,
    /// Wakes from the wait since boot, wrapping.
    pub wakes: u32,
}

/// One hart's idle account.
pub struct IdleAccount {
    /// The microseconds' low and high words.
    idle: [AtomicU32; 2],
    wakes: AtomicU32,
}

impl IdleAccount {
    pub const fn new() -> Self {
        Self {
            idle: [AtomicU32::new(0), AtomicU32::new(0)],
            wakes: AtomicU32::new(0),
        }
    }

    /// The hart woke after `span` in the wait. The hart's one writer.
    pub fn record(&self, span: Duration) {
        let total = self.idle().saturating_add(span);
        let [low, high] = &self.idle;
        let [total_low, total_high] = crate::words::halves(total.as_micros());
        // ORDERING: Relaxed, here and below: the account is written and read
        // on one hart, and its words publish no other data.
        low.store(total_low, Ordering::Relaxed);
        // ORDERING: Relaxed: as the low half.
        high.store(total_high, Ordering::Relaxed);
        // ORDERING: Relaxed: as the halves.
        self.wakes.store(
            self.wakes.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
    }

    /// The account now, read on the writer's hart.
    pub fn read(&self) -> IdleReading {
        IdleReading {
            idle: self.idle(),
            // ORDERING: Relaxed: read on the writer's hart; publishes nothing.
            wakes: self.wakes.load(Ordering::Relaxed),
        }
    }

    fn idle(&self) -> Duration {
        let [low, high] = &self.idle;
        // ORDERING: Relaxed: read on the writer's hart; publishes nothing.
        let high = u64::from(high.load(Ordering::Relaxed)) << 32;
        // ORDERING: Relaxed: as the high word.
        Duration::from_micros(high | u64::from(low.load(Ordering::Relaxed)))
    }
}

impl Default for IdleAccount {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spans add up past one word and each wake counts.
    #[test]
    fn spans_add_up_past_a_word_and_each_wake_counts() {
        let account = IdleAccount::new();
        assert_eq!(account.read(), IdleReading::default());
        // A wait past a word's microseconds is told whole, not by its low word.
        let hour = Duration::from_micros(3 << 32);
        account.record(hour);
        account.record(Duration::from_micros(2));
        assert_eq!(
            account.read(),
            IdleReading {
                idle: hour.saturating_add(Duration::from_micros(2)),
                wakes: 2
            }
        );
    }
}
