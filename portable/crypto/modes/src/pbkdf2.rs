//! PBKDF2 (RFC 8018, 5.2) with HMAC over a lent compression: one block of the key, whose rounds
//! its owner turns as many at a time as it may hold the engine.

use oer_portable_crypto_contracts_engine::hash::{BLOCK, BLOCK_WORDS, Hash, HashRun, Origin};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    hash::{END, length},
    hmac::Key,
};

/// One block of a derived key, on its way: the last round's code and the sum of all until it. In
/// its owner's place, erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Block<H: Hash> {
    last: H::State,
    sum: H::State,
}

impl<H: Hash> Default for Block<H> {
    fn default() -> Self {
        Self {
            last: H::State::default(),
            sum: H::State::default(),
        }
    }
}

impl<H: Hash<State = [u32; W]>, const W: usize> Block<H> {
    /// The first round, of the block `number` (from 1): the code of `salt` and the number under
    /// the password's `key`.
    ///
    /// # Errors
    ///
    /// The engine stopped, and the block is erased.
    pub fn begin<R: HashRun<H>>(
        &mut self,
        run: &mut R,
        key: &Key<H>,
        salt: &[u8],
        number: u32,
    ) -> Result<(), R::Stop> {
        let begun = key.tag(run, [salt, &number.to_be_bytes()], &mut self.last);
        self.sum = self.last;
        begun
    }

    /// `rounds` more: each the code of the code before it. The end of a round's message is
    /// the same every time, and is written once.
    ///
    /// # Errors
    ///
    /// The engine stopped, and the block is erased.
    pub fn go_on<R: HashRun<H>>(
        &mut self,
        run: &mut R,
        key: &Key<H>,
        rounds: u32,
    ) -> Result<(), R::Stop> {
        const {
            if W + 1 + 2 > BLOCK_WORDS {
                panic!("a digest and its padding fit one block");
            }
        }
        let mut block = [0; BLOCK_WORDS];
        for (word, value) in block.iter_mut().skip(W).zip([END]) {
            *word = value;
        }
        let [.., high, low] = &mut block;
        [*high, *low] = const { length((BLOCK + 4 * W) as u64) };
        run.write(&block);
        for _ in 0..rounds {
            let round = Self::round(&mut self.last, run, key);
            if round.is_err() {
                self.zeroize();
                return round;
            }
            for (sum, word) in self.sum.iter_mut().zip(&self.last) {
                *sum ^= *word;
            }
        }
        Ok(())
    }

    fn round<R: HashRun<H>>(code: &mut [u32; W], run: &mut R, key: &Key<H>) -> Result<(), R::Stop> {
        run.write(code);
        run.compress(Origin::Given(&key.inner), code)?;
        run.write(code);
        run.compress(Origin::Given(&key.outer), code)
    }

    /// Whether nothing of a key is in the place.
    #[cfg(any(test, feature = "test-support"))]
    pub fn is_erased(&self) -> bool {
        self.last == [0; W] && self.sum == [0; W]
    }

    /// The block of the key, once its rounds are done.
    pub const fn sum(&self) -> &[u32; W] {
        &self.sum
    }
}

#[cfg(test)]
mod tests;
