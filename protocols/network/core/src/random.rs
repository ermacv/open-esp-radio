//! Draws that no secret hangs on: when a host speaks, that not all speak at once, and the numbers of its questions.

use oer_portable_time_values::Duration;

/// SplitMix64. Any seed works, zero too.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Random(u64);

impl Random {
    pub(crate) const fn of(seed: u64) -> Self {
        Self(seed)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `wait` less up to a quarter of it.
    pub(crate) fn jitter(&mut self, wait: Duration) -> Duration {
        wait.saturating_sub(self.within(wait.divided::<4>()))
    }

    /// Some time below `whole`: the draw's high half scales it, so no 64-bit division runs.
    pub(crate) fn within(&mut self, whole: Duration) -> Duration {
        let draw = u32::try_from(self.next() >> 32).unwrap_or(0);
        let some = u64::from(draw).saturating_mul(u64::from(whole.record_micros())) >> 32;
        Duration::from_micros(some)
    }
}
