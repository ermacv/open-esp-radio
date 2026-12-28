//! Bounded PBKDF2-HMAC-SHA1 work for the WPA2 passphrase mapping. The algorithm is
//! `oer-portable-crypto-modes`'; the mapping's lengths, its rounds and its two blocks are here.

use core::convert::Infallible;

use oer_portable_crypto_contracts_engine::hash::{HashEngine, Sha1};
use oer_portable_crypto_modes::{hash, hmac, pbkdf2};
use oer_portable_crypto_software_hash::SoftwareHash;

use super::{
    PSK_PASSPHRASE_MAX_LEN, PSK_PASSPHRASE_MIN_LEN, PSK_PBKDF2_ITERATIONS, PSK_SSID_MAX_LEN, Pmk,
    PskDerivationError, Zeroize, ZeroizeOnDrop,
};

/// One owner of a pending PMK derivation. Each `step` evaluates at most one
/// HMAC, two compressions of SHA-1; the caller schedules/yields between steps. The password is
/// not kept: what is, the hash's states behind its two pads, is as secret. Drop (including async
/// cancellation) clears them, intermediate blocks and partial PMK.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct PmkDerivation {
    state: Option<State>,
}

#[derive(Zeroize, ZeroizeOnDrop)]
struct State {
    keyed: hmac::Key<Sha1>,
    ssid: heapless::Vec<u8, PSK_SSID_MAX_LEN, u8>,
    derived: pbkdf2::Block<Sha1>,
    first: [u32; 5],
    #[zeroize(skip)]
    block: Block,
    round: Rounds,
}

/// The two blocks of 20 octets that a PMK of 32 is cut of.
#[derive(Clone, Copy)]
enum Block {
    First,
    Second,
}

impl Block {
    /// Its number in the salt of its first round (RFC 8018, 5.2, step 3).
    const fn number(self) -> u32 {
        match self {
            Self::First => 1,
            Self::Second => 2,
        }
    }
}

/// A finite sequence of exactly one block's HMAC rounds.
struct Rounds(core::ops::Range<u32>);
impl Zeroize for Rounds {
    fn zeroize(&mut self) {
        self.0 = 0..0;
    }
}

impl PmkDerivation {
    pub fn new(password: &[u8], ssid: &[u8]) -> Result<Self, PskDerivationError> {
        if !(PSK_PASSPHRASE_MIN_LEN..=PSK_PASSPHRASE_MAX_LEN).contains(&password.len()) {
            return Err(PskDerivationError::InvalidPassphraseLength);
        }
        if ssid.is_empty() || ssid.len() > PSK_SSID_MAX_LEN {
            return Err(PskDerivationError::InvalidSsidLength);
        }
        let ssid =
            heapless::Vec::from_slice(ssid).map_err(|_| PskDerivationError::InvalidSsidLength)?;
        let mut state = State {
            keyed: hmac::Key::default(),
            ssid,
            derived: pbkdf2::Block::default(),
            first: [0; 5],
            block: Block::First,
            round: Rounds(0..PSK_PBKDF2_ITERATIONS),
        };
        let Ok(()) =
            HashEngine::<Sha1>::with_run(&mut SoftwareHash, |run| state.keyed.set(run, password))
                .flatten();
        Ok(Self { state: Some(state) })
    }

    /// Returns the PMK once, after exactly 8192 steps. Afterwards this owner
    /// is erased and further steps do no work and return `None`.
    pub fn step(&mut self) -> Option<Pmk> {
        self.step_with(&mut SoftwareHash)
    }

    fn step_with(&mut self, engine: &mut impl HashEngine<Sha1, Stop = Infallible>) -> Option<Pmk> {
        let result = self.state.as_mut()?.advance(engine);
        if result.is_some() {
            self.zeroize();
        }
        result
    }
}

impl State {
    fn advance(&mut self, engine: &mut impl HashEngine<Sha1, Stop = Infallible>) -> Option<Pmk> {
        // One round a call, also when a block finishes: no second block is
        // started in the same step.
        let round = self.round.0.next()?;
        let Ok(()) = engine
            .with_run(|run| {
                if round == 0 {
                    let number = self.block.number();
                    self.derived.begin(run, &self.keyed, &self.ssid, number)
                } else {
                    self.derived.go_on(run, &self.keyed, 1)
                }
            })
            .flatten();
        if !self.round.0.is_empty() {
            return None;
        }
        match self.block {
            Block::First => {
                self.first = *self.derived.sum();
                self.block = Block::Second;
                self.round = Rounds(0..PSK_PBKDF2_ITERATIONS);
                self.derived.zeroize();
                None
            }
            Block::Second => {
                // The key's 32 octets are the first block and the head of the second
                // (RFC 8018, 5.2, step 4).
                let mut pmk = Pmk([0; 32]);
                let mut octets = pmk.0.iter_mut();
                hash::octets(&self.first, &mut octets);
                hash::octets(self.derived.sum(), &mut octets);
                Some(pmk)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_crypto_contracts_engine::hash::{HashRun, Origin};
    use oer_portable_crypto_software_hash::SoftwareRun;

    /// The software engine with its compressions counted.
    #[derive(Default)]
    struct Counted(usize);
    struct CountedRun<'a>(SoftwareRun, &'a mut usize);

    impl HashEngine<Sha1> for Counted {
        type Stop = Infallible;
        type Run<'a> = CountedRun<'a>;
        fn with_run<'a, T>(
            &'a mut self,
            body: impl FnOnce(&mut Self::Run<'a>) -> T,
        ) -> Result<T, Infallible> {
            Ok(body(&mut CountedRun(SoftwareRun::default(), &mut self.0)))
        }
    }

    impl HashRun<Sha1> for CountedRun<'_> {
        type Stop = Infallible;
        fn write<const N: usize>(&mut self, first: &[u32; N]) {
            HashRun::<Sha1>::write(&mut self.0, first);
        }
        fn compress(
            &mut self,
            origin: Origin<'_, [u32; 5]>,
            state: &mut [u32; 5],
        ) -> Result<(), Infallible> {
            *self.1 += 1;
            HashRun::<Sha1>::compress(&mut self.0, origin, state)
        }
    }

    #[test]
    fn rfc6070_and_another_implementation_agree_at_two_compressions_a_step() {
        // RFC 6070 section 2, c=4096. WPA2 requests 32 bytes; the RFC's
        // 20-byte result is the prefix of the same PBKDF2 stream.
        let mut derive = PmkDerivation::new(b"password", b"salt").unwrap();
        for step in 1..=8192 {
            let mut engine = Counted::default();
            let result = derive.step_with(&mut engine);
            assert_eq!(engine.0, 2, "an HMAC whose pads are behind it");
            if step < 8192 {
                assert!(result.is_none());
            } else {
                let result = result.unwrap();
                assert_eq!(
                    &result.0[..20],
                    &[
                        0x4b, 0x00, 0x79, 0x01, 0xb7, 0x65, 0x48, 0x9a, 0xbe, 0xad, 0x49, 0xd9,
                        0x26, 0xf7, 0x21, 0xd0, 0x65, 0xa4, 0x29, 0xc1
                    ]
                );
                let mut previous = [0; 32];
                ::pbkdf2::pbkdf2_hmac::<::sha1::Sha1>(b"password", b"salt", 4096, &mut previous);
                assert_eq!(result.0, previous);
            }
        }
        assert!(derive.state.is_none());
        let mut engine = Counted::default();
        assert!(derive.step_with(&mut engine).is_none());
        assert_eq!(engine.0, 0, "finished work compressed");
    }

    /// Each length of a password and of an SSID, and so each place of the padding, against another
    /// implementation of the whole.
    #[test]
    fn every_length_agrees_with_another_implementation() {
        let octets: std::vec::Vec<u8> = (1..=63).collect();
        let mut lengths: std::vec::Vec<_> = (8..=63).map(|password| (password, 32)).collect();
        lengths.extend((1..32).map(|ssid| (63, ssid)));
        for (password, ssid) in lengths {
            let (password, ssid) = (&octets[..password], &octets[..ssid]);
            let mut state = PmkDerivation::new(password, ssid).unwrap();
            // One round of each block, the padding's every case in it.
            let state = state.state.as_mut().unwrap();
            state.round = Rounds(0..1);
            assert!(state.advance(&mut SoftwareHash).is_none());
            state.round = Rounds(0..1);
            let mut expected = [0; 32];
            ::pbkdf2::pbkdf2_hmac::<::sha1::Sha1>(password, ssid, 1, &mut expected);
            assert_eq!(state.advance(&mut SoftwareHash).unwrap().0, expected);
        }
    }

    #[test]
    fn cancellation_erases_password_and_all_partial_blocks() {
        fn erased_on_drop<T: ZeroizeOnDrop>() {}
        erased_on_drop::<PmkDerivation>();
        erased_on_drop::<State>();
        for steps in [0, 1, 4095, 4096, 4097, 8191] {
            let mut derive = PmkDerivation::new(&[0xa5; 63], &[0x55; 32]).unwrap();
            for _ in 0..steps {
                assert!(derive.step().is_none());
            }
            // Exercise the exact State::zeroize used by Drop, before its
            // storage is released; no access after drop is needed.
            let state = derive.state.as_mut().unwrap();
            state.zeroize();
            assert!(state.keyed.is_erased());
            assert!(state.ssid.is_empty());
            assert!(state.derived.is_erased());
            assert_eq!(state.first, [0; 5]);
            assert_eq!((state.round.0.start, state.round.0.end), (0, 0));
            derive.zeroize();
            assert!(derive.state.is_none());
        }
    }

    #[test]
    fn invalid_inputs_are_rejected_before_retaining_secrets() {
        for length in [0, 7, 64] {
            assert!(matches!(
                PmkDerivation::new(&[0; 64][..length], b"ssid"),
                Err(PskDerivationError::InvalidPassphraseLength)
            ));
        }
        for length in [0, 33] {
            assert!(matches!(
                PmkDerivation::new(b"password", &[0; 33][..length]),
                Err(PskDerivationError::InvalidSsidLength)
            ));
        }
    }
}
