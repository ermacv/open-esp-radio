//! What SAE hashes before it asks a curve engine: the values of hash to
//! element, the rounds of hunting and pecking, the multiplier of a token and
//! the scalar of a Commit. The arithmetic of the curve's prime is the
//! engine's, and the two sums modulo the order are
//! [`curve::Scalar`]'s.

use oer_portable_crypto_contracts_engine::{
    curve::{self, MAP_LEN, Parity},
    engines::Engines,
    hash::{HashEngine, Sha256},
};
use oer_portable_crypto_modes::{hkdf, hmac};
use zeroize::{Zeroize, Zeroizing};

use super::{Eui48, SAE_PRIME_LEN, hmac_sha256, kdf_sha256, max_min};

/// One of the two random numbers of a Commit, above 1, or their sum modulo
/// n, which a Commit's scalar is: IEEE Std 802.11-2024, 12.4.5.3 and
/// 12.4.5.4 admit neither 0 nor 1.
pub(super) fn above_one(octets: &[u8; SAE_PRIME_LEN]) -> Option<curve::Scalar> {
    let [rest @ .., last] = octets;
    let one = rest.iter().fold(last ^ 1, |all, octet| all | octet) == 0;
    curve::Scalar::new(octets).filter(|_| !one)
}

/// `first + second` modulo n, when it may be a Commit's scalar.
pub(super) fn commit_scalar(
    first: &curve::Scalar,
    second: &curve::Scalar,
) -> Option<curve::Scalar> {
    above_one(&first.sum(second))
}

/// The scalar val of `PWE = val * PT`: H(0^32, MAX(addresses) ||
/// MIN(addresses)) mod (r - 1) + 1.
pub(super) fn token_multiplier<E: Engines>(
    local: Eui48,
    peer: Eui48,
    engines: &mut E,
) -> Result<curve::Scalar, E::Stop> {
    let hash = hmac_sha256(&[0; 32], &[&max_min(local, peer)], engines.hash())?;
    Ok(curve::Scalar::of_hash(&hash))
}

/// The two values of the hash-to-element method's password token, which are
/// mapped to points: HKDF of the network's name and password.
pub(super) fn token_values<E: Engines>(
    ssid: &[u8],
    password: &[u8],
    identifier: Option<&[u8]>,
    engines: &mut E,
) -> Result<[Zeroizing<[u8; MAP_LEN]>; 2], E::Stop> {
    let mut first = Zeroizing::new([0; MAP_LEN]);
    let mut second = Zeroizing::new([0; MAP_LEN]);
    HashEngine::<Sha256>::with_run(engines.hash(), |run| {
        let mut seed = hmac::Key::<Sha256>::default();
        let input = [password, identifier.unwrap_or(&[])];
        hkdf::extract(run, ssid, input, &mut seed)?;
        hkdf::expand(run, &seed, b"SAE Hash to Element u1 P1", &mut first)?;
        hkdf::expand(run, &seed, b"SAE Hash to Element u2 P2", &mut second)
    })
    .flatten()?;
    Ok([first, second])
}

/// One round of hunting and pecking: a candidate x coordinate, which is one
/// when it is below p and has a point, and the parity its y takes.
pub(super) struct Round {
    pub x: Zeroizing<[u8; SAE_PRIME_LEN]>,
    pub y: Parity,
}

impl Round {
    /// The round `counter` of `password` between the addresses `key`.
    pub fn new<E: Engines>(
        key: &[u8; 12],
        password: &[u8],
        counter: u8,
        engines: &mut E,
    ) -> Result<Self, E::Stop> {
        let mut seed = hmac_sha256(key, &[password, &[counter]], engines.hash())?;
        let mut x = Zeroizing::new([0; SAE_PRIME_LEN]);
        let expanded = kdf_sha256(
            &seed,
            b"SAE Hunting and Pecking",
            &curve::PRIME,
            core::array::from_mut(&mut *x),
            engines.hash(),
        );
        let round = Self {
            x,
            // The parity of the round's seed.
            y: Parity::of(&seed),
        };
        seed.zeroize();
        expanded?;
        Ok(round)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_s_scalar_is_neither_zero_nor_one() {
        let small = |value: u8| {
            let mut octets = [0; SAE_PRIME_LEN];
            octets[SAE_PRIME_LEN - 1] = value;
            octets
        };
        assert!(above_one(&small(0)).is_none());
        assert!(above_one(&small(1)).is_none());
        assert!(above_one(&small(2)).is_some());
        let mut high = small(1);
        high[0] = 1;
        assert!(above_one(&high).is_some());
        assert!(above_one(&curve::ORDER).is_none());
        // n - 1 and 1 are 0, and 2 more are 1.
        let mut last = curve::ORDER;
        last[SAE_PRIME_LEN - 1] -= 1;
        let last = above_one(&last).unwrap();
        let of = |value| curve::Scalar::new(&small(value)).unwrap();
        assert!(commit_scalar(&last, &of(1)).is_none());
        assert!(commit_scalar(&last, &of(2)).is_none());
        assert_eq!(commit_scalar(&last, &of(3)).unwrap().octets(), &small(2));
    }
}
