//! HKDF (RFC 5869) over a lent compression: [`extract`] into an HMAC's key, [`expand`] under
//! it.

use oer_portable_crypto_contracts_engine::hash::{Hash, HashRun};
use zeroize::{Zeroize, Zeroizing};

use crate::{hash, hmac::Key};

/// The pseudorandom key of the input whose pieces `input` gives under `salt`, into `key`: HMAC's
/// key at once, which is all that it is for (RFC 5869, 2.2).
///
/// # Errors
///
/// The engine stopped, and `key` is erased.
pub fn extract<'m, H: Hash, R: HashRun<H>>(
    run: &mut R,
    salt: &[u8],
    input: impl IntoIterator<Item = &'m [u8]>,
    key: &mut Key<H>,
) -> Result<(), R::Stop> {
    let mut extracted = H::State::default();
    let set = key
        .set(run, salt)
        .and_then(|()| key.tag(run, input, &mut extracted))
        .and_then(|()| {
            // The zeros behind a shorter digest are HMAC's own (RFC 2104, 2).
            let mut octets = Zeroizing::new([0; LONGEST]);
            hash::octets(&extracted, octets.iter_mut());
            key.set(run, octets.as_slice())
        });
    extracted.zeroize();
    if set.is_err() {
        key.zeroize();
    }
    set
}

/// The octets of the longest digest, SHA-256's.
const LONGEST: usize = 32;

/// Expand `key` by `info` into `output` (RFC 5869, 2.3).
///
/// # Errors
///
/// The engine stopped, and `output` is erased.
pub fn expand<H: Hash, R: HashRun<H>, const N: usize>(
    run: &mut R,
    key: &Key<H>,
    info: &[u8],
    output: &mut [u8; N],
) -> Result<(), R::Stop> {
    const {
        if N > 255 * size_of::<H::State>() {
            panic!("HKDF gives at most 255 digests");
        }
        if size_of::<H::State>() > LONGEST {
            panic!("a digest is no longer than the longest");
        }
    }
    let mut state = H::State::default();
    let mut previous = Zeroizing::new([0; LONGEST]);
    let mut expanded = Ok(());
    let mut remaining = output.iter_mut();
    for counter in 1..=u8::MAX {
        if remaining.len() == 0 {
            break;
        }
        let before = if counter == 1 {
            &[]
        } else {
            previous.get(..size_of::<H::State>()).unwrap_or(&[])
        };
        expanded = key.tag(run, [before, info, &[counter]], &mut state);
        if expanded.is_err() {
            break;
        }
        hash::octets(&state, &mut remaining);
        hash::octets(&state, previous.iter_mut());
    }
    state.zeroize();
    if expanded.is_err() {
        output.zeroize();
    }
    expanded
}

#[cfg(test)]
mod tests;
