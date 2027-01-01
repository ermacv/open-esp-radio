//! The station's random source, whose failures the console reads.

use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_memory_hand_over::one_context::Latest;

/// `source`, of which `count` says how often its health tests refused it: that is told at each refusal.
pub struct Watched<'a, S, F> {
    pub source: S,
    pub count: F,
    pub failures: &'a Latest<u32>,
}

impl<S: RandomSource, F: Fn(&S) -> u32> RandomSource for Watched<'_, S, F> {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        let filled = self.source.fill(octets);
        if filled.is_err() {
            self.failures.say((self.count)(&self.source));
        }
        filled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Refuses every second draw.
    struct Falters(u32);

    impl RandomSource for Falters {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), RandomRefused> {
            self.0 = self.0.checked_add(1).unwrap();
            if self.0.is_multiple_of(2) {
                Err(RandomRefused)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn each_refusal_is_told_and_given_on() {
        let failures = Latest::new(0);
        let mut watched = Watched {
            source: Falters(0),
            count: |falters: &Falters| falters.0 / 2,
            failures: &failures,
        };
        for told in [0, 1, 1, 2] {
            let refused = watched.fill(&mut [0; 4]).is_err();
            assert_eq!(
                (refused, failures.read()),
                (watched.source.0.is_multiple_of(2), told)
            );
        }
    }
}
