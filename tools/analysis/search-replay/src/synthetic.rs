//! Synthetic curves: a bowl, least at a word and rising with the squared
//! distance from it, read through noise as a search reads a power: the
//! mean of two conversions, each with its own noise.

use crate::{Component, Measure, Reading, Word};

/// A quadratic bowl with noise.
pub struct Bowl {
    least: Word,
    /// The rise per squared code, in quarters of a unit of power.
    rise: u32,
    /// The power at the least word.
    floor: u16,
    /// Each conversion's noise: the sum of three draws in `-noise..=noise`.
    noise: Reading,
    state: u64,
}

/// The power at the least word.
pub const FLOOR: u16 = 100;

impl Bowl {
    /// A bowl without noise.
    pub const fn exact(least: Word, rise: u32) -> Self {
        Self::noisy(least, rise, Reading::new(0), 1)
    }

    /// A bowl whose conversions each carry noise of `noise`, drawn from
    /// `seed` (not zero).
    pub const fn noisy(least: Word, rise: u32, noise: Reading, seed: u64) -> Self {
        Self {
            least,
            rise,
            floor: FLOOR,
            noise,
            state: if seed == 0 { 1 } else { seed },
        }
    }

    /// One draw in `-noise..=noise` (xorshift64).
    fn draw(&mut self) -> i64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        let span = u64::from(self.noise.get())
            .saturating_mul(2)
            .saturating_add(1);
        i64::try_from(self.state.checked_rem(span).unwrap_or_default())
            .unwrap_or_default()
            .saturating_sub(i64::from(self.noise.get()))
    }

    /// One conversion's noise.
    fn noise(&mut self) -> i64 {
        (0..3).map(|_| self.draw()).sum()
    }
}

impl Measure for Bowl {
    /// A bowl is one surface: its power does not depend on which
    /// component a search moves.
    fn measure(&mut self, _: Component, word: Word) -> u16 {
        // The power without noise at `word`.
        let square = |a: u16, b: u16| i64::from(a.abs_diff(b)).pow(2);
        let [first, second] = word;
        let [least_first, least_second] = self.least;
        let distance = square(first, least_first).saturating_add(square(second, least_second));
        let power =
            i64::from(self.floor).saturating_add(distance.saturating_mul(i64::from(self.rise)) / 4);
        let first = power.saturating_add(self.noise()).max(0);
        let second = power.saturating_add(self.noise()).max(0);
        u16::try_from(first.saturating_add(second) / 2).unwrap_or(u16::MAX)
    }
}
