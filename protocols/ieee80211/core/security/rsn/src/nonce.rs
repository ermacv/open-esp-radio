//! A separate, boot-seeded CSPRNG owner for handshake nonces and keys, and a nonce that was drawn.

use chacha20::{ChaCha20, KeyIvInit};
use cipher::StreamCipher;
use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource, draw};
use oer_protocols_ieee80211_wire::eapol::{NONCE_LEN, Nonce};
use oer_protocols_ieee80211_wire::security::overriding::SNONCE_COOKIE;
use zeroize::Zeroizing;

/// A nonce of ours, for a handshake that has none yet: it was drawn, and is not zeros.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FreshNonce(Nonce);

impl FreshNonce {
    /// A nonce of `random`.
    ///
    /// # Errors
    ///
    /// It gives none. Zeros are no draw.
    pub fn draw<R: RandomSource>(random: &mut R) -> Result<Self, RandomRefused> {
        Self::of(Nonce::new(draw(random)?)).ok_or(RandomRefused)
    }

    /// The nonce `drawn`; `None` of zeros.
    pub fn of(drawn: Nonce) -> Option<Self> {
        (!drawn.is_zero()).then_some(Self(drawn))
    }

    pub const fn get(self) -> Nonce {
        self.0
    }
}

/// An SNonce of ours, drawn for one handshake: it ends as that of a station that reads the elements of RSN
/// overriding does, on every network.
///
/// By it an access point knows that it may say all of its elements in Message 3, and the PTK binds it
/// (Wi-Fi Alliance, WPA3 Specification 4.0, 15.3). The other 26 octets are drawn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SupplicantNonce(Nonce);

impl SupplicantNonce {
    /// A nonce of `random`.
    ///
    /// # Errors
    ///
    /// It gives none. Zeros are no draw.
    pub fn draw<R: RandomSource>(random: &mut R) -> Result<Self, RandomRefused> {
        let drawn: [u8; 26] = draw(random)?;
        if drawn == [0; 26] {
            return Err(RandomRefused);
        }
        let mut nonce = [0; NONCE_LEN];
        for (octet, said) in nonce.iter_mut().zip(drawn.into_iter().chain(SNONCE_COOKIE)) {
            *octet = said;
        }
        Ok(Self(Nonce::new(nonce)))
    }

    pub const fn get(self) -> Nonce {
        self.0
    }
}

/// A ChaCha20 stream seeded once with 256 bits from the composition's sole
/// hardware entropy owner. The stream is never reset for a new association.
/// Its cipher state and buffered output are erased on drop.
pub struct SNonceSource(ChaCha20);

impl SNonceSource {
    /// `fill` must supply 256 bits of fresh cryptographic entropy. It is
    /// called exactly once. Its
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
    fn zeros_are_no_nonce() {
        struct Fills(u8);
        impl RandomSource for Fills {
            fn fill(&mut self, octets: &mut [u8]) -> Result<(), RandomRefused> {
                octets.fill(self.0);
                Ok(())
            }
        }
        assert_eq!(FreshNonce::draw(&mut Fills(0)), Err(RandomRefused));
        let drawn = FreshNonce::draw(&mut Fills(7)).map(FreshNonce::get);
        assert_eq!(drawn, Ok(Nonce::new([7; 32])));
        // A station's: 26 octets are drawn, and the last six are the same on every network.
        assert_eq!(SupplicantNonce::draw(&mut Fills(0)), Err(RandomRefused));
        let drawn = SupplicantNonce::draw(&mut Fills(7)).unwrap().get();
        let (random, cookie) = drawn.octets().split_at(26);
        assert_eq!(random, [7; 26]);
        assert_eq!(cookie, [0x50, 0x6f, 0x9a, 0, 0, 0x29]);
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
