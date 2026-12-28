//! HMAC (RFC 2104) over a lent compression. A [`Key`] is the two states behind the key's pads,
//! from which every code under it begins: they are hashed once for as many codes as it makes.

use oer_portable_crypto_contracts_engine::hash::{
    BLOCK, BLOCK_WORDS, BlockWords, Hash, HashEngine, HashRun, Origin,
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::hash::{Before, END, absorb, length};

/// The place of an HMAC's key: the states of the inner and of the outer hash behind their pads,
/// which are as secret as the key. Zeros until [`Key::set`], and erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Key<H: Hash> {
    pub(crate) inner: H::State,
    pub(crate) outer: H::State,
}

impl<H: Hash> Default for Key<H> {
    fn default() -> Self {
        Self {
            inner: H::State::default(),
            outer: H::State::default(),
        }
    }
}

impl<H: Hash> Key<H> {
    /// Take `key`: one longer than a block by its digest (RFC 2104, 2).
    ///
    /// # Errors
    ///
    /// The engine stopped, and the place is erased.
    pub fn set<R: HashRun<H>>(&mut self, run: &mut R, key: &[u8]) -> Result<(), R::Stop> {
        let set = self.pads(run, key);
        if set.is_err() {
            self.zeroize();
        }
        set
    }

    /// Whether nothing of a key is in the place.
    #[cfg(any(test, feature = "test-support"))]
    pub fn is_erased(&self) -> bool {
        [&self.inner, &self.outer]
            .iter()
            .all(|state| state.as_ref().iter().all(|word| *word == 0))
    }

    fn pads<R: HashRun<H>>(&mut self, run: &mut R, key: &[u8]) -> Result<(), R::Stop> {
        let mut padded = Padded([0; BLOCK_WORDS]);
        if key.len() > BLOCK {
            absorb::<H, R>(run, &Before::Nothing, [key], &mut self.inner)?;
            for (word, value) in padded.0.iter_mut().zip(self.inner.as_ref()) {
                *word = *value;
            }
        } else {
            let mut octets = key.iter();
            for word in &mut padded.0 {
                let mut value = [0; 4];
                for (target, octet) in value.iter_mut().zip(&mut octets) {
                    *target = *octet;
                }
                *word = u32::from_le_bytes(value);
            }
        }
        // SOURCE: RFC 2104, 2: `ipad` and `opad`.
        padded.turn([0; 4], [0x36; 4]);
        run.write(&padded.0);
        run.compress(Origin::Initial, &mut self.inner)?;
        padded.turn([0x36; 4], [0x5c; 4]);
        run.write(&padded.0);
        run.compress(Origin::Initial, &mut self.outer)
    }

    /// The code of the message whose pieces `message` gives, into `code`.
    ///
    /// # Errors
    ///
    /// The engine stopped, and `code` is erased.
    pub fn tag<'m, R: HashRun<H>>(
        &self,
        run: &mut R,
        message: impl IntoIterator<Item = &'m [u8]>,
        code: &mut H::State,
    ) -> Result<(), R::Stop> {
        absorb::<H, R>(run, &Before::Pad(&self.inner), message, code)?;
        // The inner digest is the outer hash's message, and fits one block with its padding.
        let mut last = Padded([0; BLOCK_WORDS]);
        let mut octets = BLOCK as u64;
        for (word, value) in last
            .0
            .iter_mut()
            .zip(code.as_ref().iter().chain(core::iter::once(&END)))
        {
            *word = *value;
        }
        for _ in code.as_ref() {
            octets = octets.saturating_add(4);
        }
        let [.., high, low] = &mut last.0;
        [*high, *low] = length(octets);
        run.write(&last.0);
        let ended = run.compress(Origin::Given(&self.outer), code);
        if ended.is_err() {
            code.zeroize();
        }
        ended
    }

    /// Whether `expected` is the first octets of the message's code, compared in constant
    /// time.
    ///
    /// # Errors
    ///
    /// They are not, or the engine stopped.
    pub fn verify<'m, R: HashRun<H>, const T: usize>(
        &self,
        run: &mut R,
        message: impl IntoIterator<Item = &'m [u8]>,
        expected: &[u8; T],
    ) -> Result<(), HmacVerifyError<R::Stop>> {
        const {
            if T == 0 || T > size_of::<H::State>() {
                panic!("a code has at least one octet and at most its digest's");
            }
        }
        let mut code = H::State::default();
        self.tag(run, message, &mut code)
            .map_err(HmacVerifyError::Engine)?;
        let mut octets = [0; T];
        crate::hash::octets(&code, &mut octets);
        code.zeroize();
        let equal = crate::compare::constant_time_eq(octets.iter(), expected.iter());
        octets.zeroize();
        if equal {
            Ok(())
        } else {
            Err(HmacVerifyError::InvalidCode)
        }
    }
}

/// Why a code did not verify.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HmacVerifyError<S> {
    /// It is not the message's under the key.
    InvalidCode,
    /// The engine stopped.
    Engine(S),
}

/// The code of one message under a key of its own, over `engine`, into `code`.
///
/// # Errors
///
/// The engine stopped, and `code` is erased.
pub fn tag<'m, H: Hash, E: HashEngine<H>>(
    engine: &mut E,
    key: &[u8],
    message: impl IntoIterator<Item = &'m [u8]>,
    code: &mut H::State,
) -> Result<(), E::Stop> {
    let coded = engine
        .with_run(|run| {
            let mut keyed = Key::<H>::default();
            keyed.set(run, key)?;
            keyed.tag(run, message, code)
        })
        .flatten();
    if coded.is_err() {
        code.zeroize();
    }
    coded
}

/// Whether `expected` is the first octets of the code of one message under a key of its own,
/// over `engine`, as [`Key::verify`].
///
/// # Errors
///
/// They are not, or the engine stopped.
pub fn verify<'m, H: Hash, E: HashEngine<H>, const T: usize>(
    engine: &mut E,
    key: &[u8],
    message: impl IntoIterator<Item = &'m [u8]>,
    expected: &[u8; T],
) -> Result<(), HmacVerifyError<E::Stop>> {
    engine
        .with_run(|run| {
            let mut keyed = Key::<H>::default();
            keyed.set(run, key).map_err(HmacVerifyError::Engine)?;
            keyed.verify(run, message, expected)
        })
        .map_err(HmacVerifyError::Engine)
        .flatten()
}

/// A block of the hash that holds a key or a digest, erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
struct Padded(BlockWords);

impl Padded {
    /// Take the octets of the pad `from` out of the block, and put those of `into` in.
    fn turn(&mut self, from: [u8; 4], into: [u8; 4]) {
        for word in &mut self.0 {
            *word ^= u32::from_le_bytes(from) ^ u32::from_le_bytes(into);
        }
    }
}

#[cfg(test)]
mod tests;
