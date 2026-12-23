//! A separate, boot-seeded CSPRNG owner for handshake nonces and keys.

use chacha20::{ChaCha20, KeyIvInit};
use cipher::StreamCipher;
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use zeroize::Zeroizing;

/// A ChaCha20 stream seeded once with 256 bits from the composition's sole
/// hardware entropy owner. The stream is never reset for a new association.
/// Its cipher state and buffered output are erased on drop.
pub struct SNonceSource(ChaCha20);

impl SNonceSource {
    /// `fill` must supply 256 bits of fresh cryptographic entropy. It is
    /// called exactly once, before the hardware owner moves to P2. Its
    /// error returns unchanged, and no stream exists without a seed.
    pub fn from_entropy<E>(fill: impl FnOnce(&mut [u8; 32]) -> Result<(), E>) -> Result<Self, E> {
        let mut seed = Zeroizing::new([0; 32]);
        fill(&mut seed)?;
        // The nonce is fixed within this stream; every boot has a fresh key.
        Ok(Self(ChaCha20::new((&*seed).into(), (&[0; 12]).into())))
    }

    /// Fails closed if the stream's finite counter is exhausted. The caller
    /// must stop the association rather than substitute a repeated nonce.
    pub fn next_nonce(
        &mut self,
    ) -> Result<oer_protocols_ieee80211_wire::eapol::Nonce, chacha20::cipher::StreamCipherError>
    {
        let mut nonce = [0; oer_protocols_ieee80211_wire::eapol::NONCE_LEN];
        self.0.try_apply_keystream(&mut nonce)?;
        Ok(oer_protocols_ieee80211_wire::eapol::Nonce::new(nonce))
    }
}

/// The stream as a step's random source: a spent counter refuses the draw.
impl RandomSource for SNonceSource {
    fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
        // The stream is combined into its destination, so that starts at zero.
        octets.fill(0);
        self.0
            .try_apply_keystream(octets)
            .map_err(|_| RandomRefused)
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::arithmetic_side_effects,
        clippy::unreachable,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )]
    use super::*;

    #[test]
    fn seeds_once_and_advances_across_handshakes() {
        let mut seeds = 0;
        let mut source = SNonceSource::from_entropy(|seed| {
            seeds += 1;
            seed.fill(0x42);
            Ok::<(), ()>(())
        })
        .unwrap();
        let first = source.next_nonce().unwrap();
        let second = source.next_nonce().unwrap();
        assert_eq!(seeds, 1);
        assert_ne!(first, second);
        assert_ne!(first, oer_protocols_ieee80211_wire::eapol::Nonce::ZERO);
        fn wipes_on_drop<T: zeroize::ZeroizeOnDrop>() {}
        wipes_on_drop::<ChaCha20>();
    }

    #[test]
    fn a_draw_is_the_stream_whatever_its_destination_held() {
        let source = || {
            SNonceSource::from_entropy(|seed| {
                seed.fill(0x42);
                Ok::<(), ()>(())
            })
            .unwrap()
        };
        let nonce = source().next_nonce().unwrap();
        let mut octets = [0xa5; 32];
        source().fill(&mut octets).unwrap();
        assert_eq!(&octets, nonce.octets());
    }

    #[test]
    fn a_failed_seed_builds_no_stream() {
        assert!(matches!(
            SNonceSource::from_entropy(|seed| {
                seed.fill(0x42);
                Err("entropy")
            }),
            Err("entropy")
        ));
    }
}
