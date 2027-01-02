#![no_std]
#![forbid(unsafe_code)]

//! Draws that no secret hangs on: when a host speaks, that not all speak at once, and the numbers of its questions. Who
//! could gain by foretelling one takes it from a source of random octets (`oer-portable-crypto-contracts-engine`).

use oer_portable_time_values::Duration;

/// The draws from a seed, one behind another: SplitMix64. Any seed works, zero too.
#[derive(Clone, Copy, Debug)]
pub struct Chance(u64);

impl Chance {
    /// Two that begin with one seed draw alike.
    #[must_use]
    pub const fn of(seed: u64) -> Self {
        Self(seed)
    }

    /// The next number.
    #[expect(
        clippy::should_implement_trait,
        reason = "it never ends, so it is no iterator"
    )]
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `wait` less up to a quarter of it.
    pub fn jitter(&mut self, wait: Duration) -> Duration {
        wait.saturating_sub(self.within(wait.divided::<4>()))
    }

    /// Some time below `whole`: the draw's high half scales it, so no 64-bit division runs.
    pub fn within(&mut self, whole: Duration) -> Duration {
        let draw = u32::try_from(self.next() >> 32).unwrap_or(0);
        let some = u64::from(draw).saturating_mul(u64::from(whole.record_micros())) >> 32;
        Duration::from_micros(some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_lies_within_its_whole_and_is_another_each_time() {
        let mut chance = Chance::of(0);
        let whole = Duration::from_millis(250);
        let (one, other) = (chance.within(whole), chance.within(whole));
        assert!(one < whole && other < whole && one != other);
        assert_eq!(chance.within(Duration::ZERO), Duration::ZERO);
        for _ in 0..100 {
            let wait = chance.jitter(whole);
            assert!(wait <= whole && wait > whole.divided::<2>());
        }
        assert_eq!(Chance::of(7).next(), Chance::of(7).next());
    }
}
