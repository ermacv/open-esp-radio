//! What the engine draws its backoffs of.

use oer_protocols_ieee80211_contracts_lower_mac::{BackoffDraw, BackoffSource};

/// The backoffs of the radio, drawn so that two that send at once do not meet at each frame: two
/// radios of one program draw apart, by a word of the chip's generator.
pub(crate) struct Draws(u32);

impl Draws {
    /// Those that begin at `seed`.
    pub(crate) const fn of(seed: u32) -> Self {
        Self(seed | 1)
    }
}

impl BackoffSource for Draws {
    fn draw(&mut self) -> BackoffDraw {
        // Marsaglia's xorshift with 13, 17 and 5: every word but zero in turn.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        BackoffDraw(self.0)
    }
}
