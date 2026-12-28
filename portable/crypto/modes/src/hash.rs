//! The hash of a message by SHA-1 or SHA-256 (FIPS 180-4) over a lent compression: its padding
//! and its blocks. [`digest`] hashes a message given in pieces.

use oer_portable_crypto_contracts_engine::hash::{
    BLOCK, BLOCK_WORDS, BlockWords, Hash, HashEngine, HashRun, Origin,
};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// The hash of the message whose pieces `message` gives, over `engine`, into `state`.
///
/// # Errors
///
/// The engine stopped, and `state` is erased.
pub fn digest<'m, H: Hash, E: HashEngine<H>>(
    engine: &mut E,
    message: impl IntoIterator<Item = &'m [u8]>,
    state: &mut H::State,
) -> Result<(), E::Stop> {
    engine
        .with_run(|run| absorb::<H, _>(run, &Before::Nothing, message, state))
        .flatten()
}

/// The octets of the digest `state` into the next places of `into`, as many as it has or as there
/// are: a longer output takes the digests one behind the other from one iterator.
pub fn octets<'o>(state: &impl AsRef<[u32]>, into: impl IntoIterator<Item = &'o mut u8>) {
    // The digest's octet first: its end takes no place.
    for (value, octet) in of(state).zip(into) {
        *octet = value;
    }
}

/// The octets of `state`, in their order.
fn of(state: &impl AsRef<[u32]>) -> impl Iterator<Item = u8> {
    state.as_ref().iter().flat_map(|word| word.to_le_bytes())
}

/// What a message stands behind.
pub(crate) enum Before<'s, S> {
    /// Nothing: its hash begins with it.
    Nothing,
    /// One block, whose state this is: a key's pad (RFC 2104, 4).
    Pad(&'s S),
}

/// The hash of `message` behind `before` into `state`, which is erased when the engine stops.
pub(crate) fn absorb<'m, H: Hash, R: HashRun<H>>(
    run: &mut R,
    before: &Before<'_, H::State>,
    message: impl IntoIterator<Item = &'m [u8]>,
    state: &mut H::State,
) -> Result<(), R::Stop> {
    let hashed = blocks::<H, R>(run, before, message, state);
    if hashed.is_err() {
        state.zeroize();
    }
    hashed
}

fn blocks<'m, H: Hash, R: HashRun<H>>(
    run: &mut R,
    before: &Before<'_, H::State>,
    message: impl IntoIterator<Item = &'m [u8]>,
    state: &mut H::State,
) -> Result<(), R::Stop> {
    let mut filled = Filled::EMPTY;
    let mut octets: u64 = match before {
        Before::Nothing => 0,
        // `usize` is at most 64 bits on every target: the widening is lossless.
        Before::Pad(_) => BLOCK as u64,
    };
    let mut next = match *before {
        Before::Nothing => Origin::Initial,
        Before::Pad(state) => Origin::Given(state),
    };
    for octet in message.into_iter().flatten() {
        filled.put(*octet);
        octets = octets.saturating_add(1);
        if filled.is_full() {
            run.write(&filled.block);
            run.compress(core::mem::replace(&mut next, Origin::InPlace), state)?;
            filled.zeroize();
        }
    }
    // SOURCE: FIPS 180-4, 5.1.1: one bit, zeros, and the length in bits as a big-endian number of
    // 64 bits at the end of a block.
    filled.put(0b1000_0000);
    if filled.octets > BLOCK - LENGTH {
        run.write(&filled.block);
        run.compress(core::mem::replace(&mut next, Origin::InPlace), state)?;
        filled.zeroize();
    }
    let [.., high, low] = &mut filled.block;
    [*high, *low] = length(octets);
    run.write(&filled.block);
    run.compress(next, state)
}

/// The octets of a message's length.
const LENGTH: usize = 8;

/// The last two words of a message of `octets` octets.
pub(crate) const fn length(octets: u64) -> [u32; 2] {
    let [a, b, c, d, e, f, g, h] = octets.saturating_mul(8).to_be_bytes();
    [
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
    ]
}

/// The word that the padding begins with, behind a whole number of words.
pub(crate) const END: u32 = u32::from_le_bytes([0b1000_0000, 0, 0, 0]);

/// A block that is being filled, zeros behind its octets.
#[derive(Zeroize, ZeroizeOnDrop)]
struct Filled {
    block: BlockWords,
    octets: usize,
}

impl Filled {
    const EMPTY: Self = Self {
        block: [0; BLOCK_WORDS],
        octets: 0,
    };

    /// `octet` behind the last one. A block that is full takes none: whoever fills it empties it
    /// first.
    fn put(&mut self, octet: u8) {
        let mut word = [0; 4];
        if let (Some(target), Some(place)) = (
            self.block.get_mut(self.octets / 4),
            word.get_mut(self.octets % 4),
        ) {
            *place = octet;
            *target |= u32::from_le_bytes(word);
            self.octets = self.octets.saturating_add(1);
        }
    }

    const fn is_full(&self) -> bool {
        self.octets == BLOCK
    }
}

#[cfg(test)]
mod tests;
