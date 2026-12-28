//! Bounded PBKDF2-HMAC-SHA1 work for the WPA2 passphrase mapping. The algorithm is
//! `oer-portable-crypto-modes`'; the mapping's lengths, its rounds and its two blocks are here.

use core::num::NonZeroU16;

use oer_portable_crypto_contracts_engine::{
    engines::Engines,
    hash::{HashEngine, Sha1},
};
use oer_portable_crypto_modes::{hash, hmac, pbkdf2};

use super::{
    PSK_PASSPHRASE_MAX_LEN, PSK_PASSPHRASE_MIN_LEN, PSK_PBKDF2_ITERATIONS, PSK_SSID_MAX_LEN, Pmk,
    PskDerivationError, Zeroize, ZeroizeOnDrop,
};

/// How many rounds of a key one turn takes, each two compressions of SHA-1: a value of the
/// composition's, which knows what its engine takes for one and whom a turn holds off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RoundsATurn(NonZeroU16);

impl RoundsATurn {
    pub const fn new(rounds: NonZeroU16) -> Self {
        Self(rounds)
    }
}

/// How a derivation is after a turn.
#[must_use]
pub enum PmkProgress {
    /// Another turn is wanted.
    Going,
    /// The key, once.
    Derived(Pmk),
    /// It had ended before, by its key or by a stop: nothing was done.
    Over,
}

/// One owner of a pending PMK derivation. Each [`Self::step`] evaluates as many rounds as its caller
/// says; the caller schedules/yields between steps. The password is
/// not kept: what is, the hash's states behind its two pads, is as secret. Drop (including async
/// cancellation) clears them, intermediate blocks and partial PMK.
pub struct PmkDerivation {
    work: Work,
}

/// What there is of a derivation: all of it, or nothing.
enum Work {
    Derives(State),
    /// The key was given, or the engine stopped.
    Over,
}

impl Zeroize for PmkDerivation {
    /// What is let go here erases itself ([`State`]).
    fn zeroize(&mut self) {
        self.work = Work::Over;
    }
}

/// By [`State`]'s own drop.
impl ZeroizeOnDrop for PmkDerivation {}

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

/// A finite sequence of exactly one block's HMAC rounds: those that are left.
struct Rounds(core::ops::Range<u32>);
impl Rounds {
    fn left(&self) -> u32 {
        self.0.end.saturating_sub(self.0.start)
    }
}
impl Zeroize for Rounds {
    fn zeroize(&mut self) {
        self.0 = 0..0;
    }
}

impl PmkDerivation {
    /// The derivation of `password`'s key for the network `ssid`, no round of which is done.
    ///
    /// # Errors
    ///
    /// A length is none of the mapping's, or the engine stopped as the password was hashed.
    pub fn new<E: Engines>(
        password: &[u8],
        ssid: &[u8],
        engines: &mut E,
    ) -> Result<Self, PskDerivationError<E::Stop>> {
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
        HashEngine::<Sha1>::with_run(engines.hash(), |run| state.keyed.set(run, password))
            .flatten()
            .map_err(PskDerivationError::Engine)?;
        Ok(Self {
            work: Work::Derives(state),
        })
    }

    /// Do `rounds` more, at most to the end of one of the key's two blocks, in one loan of the hash
    /// engine.
    ///
    /// # Errors
    ///
    /// The engine stopped: the derivation is over, and erased. Another may be begun.
    pub fn step<E: Engines>(
        &mut self,
        rounds: RoundsATurn,
        engines: &mut E,
    ) -> Result<PmkProgress, E::Stop> {
        let Work::Derives(state) = &mut self.work else {
            return Ok(PmkProgress::Over);
        };
        let progress = state.advance(rounds, engines);
        if !matches!(progress, Ok(PmkProgress::Going)) {
            self.zeroize();
        }
        progress
    }
}

impl State {
    fn advance<E: Engines>(
        &mut self,
        RoundsATurn(rounds): RoundsATurn,
        engines: &mut E,
    ) -> Result<PmkProgress, E::Stop> {
        let begins = self.round.0.start == 0;
        let turn = u32::from(rounds.get()).min(self.round.left());
        HashEngine::<Sha1>::with_run(engines.hash(), |run| {
            if begins {
                let number = self.block.number();
                self.derived.begin(run, &self.keyed, &self.ssid, number)?;
            }
            // The block's first round is its beginning.
            let more = turn.saturating_sub(u32::from(begins));
            self.derived.go_on(run, &self.keyed, more)
        })
        .flatten()?;
        self.round.0.start = self.round.0.start.saturating_add(turn);
        if self.round.left() > 0 {
            return Ok(PmkProgress::Going);
        }
        match self.block {
            Block::First => {
                self.first = *self.derived.sum();
                self.block = Block::Second;
                self.round = Rounds(0..PSK_PBKDF2_ITERATIONS);
                self.derived.zeroize();
                Ok(PmkProgress::Going)
            }
            Block::Second => {
                // The key's 32 octets are the first block and the head of the second
                // (RFC 8018, 5.2, step 4).
                let mut pmk = Pmk([0; 32]);
                let mut octets = pmk.0.iter_mut();
                hash::octets(&self.first, &mut octets);
                hash::octets(self.derived.sum(), &mut octets);
                Ok(PmkProgress::Derived(pmk))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_engine::{Unstopped, refusing, software};
    use core::convert::Infallible;
    use oer_portable_crypto_contracts_engine::{
        block::EngineStopped,
        engines::Pair,
        hash::{Hash, HashRun, Origin},
    };
    use oer_portable_crypto_software_aes::SoftwareAes128;
    use oer_portable_crypto_software_hash::SoftwareRun;

    const fn rounds(rounds: u16) -> RoundsATurn {
        RoundsATurn::new(NonZeroU16::new(rounds).unwrap())
    }

    impl PmkDerivation {
        fn pending(&mut self) -> &mut State {
            let Work::Derives(state) = &mut self.work else {
                panic!("it goes on");
            };
            state
        }
    }

    /// The software engine with its loans and compressions counted.
    #[derive(Default)]
    struct Counted {
        loans: usize,
        compressions: usize,
    }
    struct CountedRun<'a>(SoftwareRun, &'a mut usize);

    impl<H: Hash> HashEngine<H> for Counted
    where
        SoftwareRun: HashRun<H, Stop = Infallible>,
    {
        type Stop = Infallible;
        type Run<'a> = CountedRun<'a>;
        fn with_run<'a, T>(
            &'a mut self,
            body: impl FnOnce(&mut Self::Run<'a>) -> T,
        ) -> Result<T, Infallible> {
            self.loans += 1;
            Ok(body(&mut CountedRun(
                SoftwareRun::default(),
                &mut self.compressions,
            )))
        }
    }

    impl<H: Hash> HashRun<H> for CountedRun<'_>
    where
        SoftwareRun: HashRun<H, Stop = Infallible>,
    {
        type Stop = Infallible;
        fn write<const N: usize>(&mut self, first: &[u32; N]) {
            HashRun::<H>::write(&mut self.0, first);
        }
        fn compress(
            &mut self,
            origin: Origin<'_, H::State>,
            state: &mut H::State,
        ) -> Result<(), Infallible> {
            *self.1 += 1;
            HashRun::<H>::compress(&mut self.0, origin, state)
        }
    }

    fn counted() -> Pair<SoftwareAes128, Counted> {
        Pair {
            aes: SoftwareAes128,
            hash: Counted::default(),
        }
    }

    /// The key is the standard's however many rounds a turn takes, a turn is one loan, and a round is
    /// two compressions.
    #[test]
    fn rfc6070_and_another_implementation_agree_whatever_a_turn_takes() {
        // RFC 6070 section 2, c=4096. WPA2 requests 32 bytes; the RFC's
        // 20-byte result is the prefix of the same PBKDF2 stream.
        const FIRST: [u8; 20] = [
            0x4b, 0x00, 0x79, 0x01, 0xb7, 0x65, 0x48, 0x9a, 0xbe, 0xad, 0x49, 0xd9, 0x26, 0xf7,
            0x21, 0xd0, 0x65, 0xa4, 0x29, 0xc1,
        ];
        let mut expected = [0; 32];
        ::pbkdf2::pbkdf2_hmac::<::sha1::Sha1>(b"password", b"salt", 4096, &mut expected);
        assert_eq!(expected[..20], FIRST);
        // Of a turn that does not divide a block's rounds the last is shorter.
        for (turn, turns) in [(1, 8192), (16, 512), (100, 82), (u16::MAX, 2)] {
            let mut engines = counted();
            let mut derive = PmkDerivation::new(b"password", b"salt", &mut engines).unwrap();
            assert_eq!((engines.hash.loans, engines.hash.compressions), (1, 2));
            for step in 1..=turns {
                match derive.step(rounds(turn), &mut engines).done() {
                    PmkProgress::Going => assert!(step < turns, "{turn}"),
                    PmkProgress::Derived(pmk) => {
                        assert_eq!(step, turns, "{turn}");
                        assert_eq!(pmk.0, expected);
                    }
                    PmkProgress::Over => panic!("it goes on"),
                }
            }
            assert_eq!(engines.hash.loans, 1 + turns);
            assert_eq!(engines.hash.compressions, 2 + 2 * 8192);
            assert!(matches!(derive.work, Work::Over));
            assert!(matches!(
                derive.step(rounds(turn), &mut engines),
                Ok(PmkProgress::Over)
            ));
            assert_eq!(engines.hash.loans, 1 + turns, "finished work was done");
        }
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
            let mut state = PmkDerivation::new(password, ssid, &mut software()).unwrap();
            // One round of each block, the padding's every case in it.
            let state = state.pending();
            state.round = Rounds(0..1);
            assert!(matches!(
                state.advance(rounds(16), &mut software()).done(),
                PmkProgress::Going
            ));
            state.round = Rounds(0..1);
            let mut expected = [0; 32];
            ::pbkdf2::pbkdf2_hmac::<::sha1::Sha1>(password, ssid, 1, &mut expected);
            let PmkProgress::Derived(pmk) = state.advance(rounds(16), &mut software()).done()
            else {
                panic!("the second block ends it");
            };
            assert_eq!(pmk.0, expected);
        }
    }

    #[test]
    fn cancellation_erases_password_and_all_partial_blocks() {
        fn erased_on_drop<T: ZeroizeOnDrop>() {}
        erased_on_drop::<PmkDerivation>();
        erased_on_drop::<State>();
        for steps in [0, 1, 255, 256, 257, 511] {
            let mut derive = PmkDerivation::new(&[0xa5; 63], &[0x55; 32], &mut software()).unwrap();
            for _ in 0..steps {
                assert!(matches!(
                    derive.step(rounds(16), &mut software()).done(),
                    PmkProgress::Going
                ));
            }
            // Exercise the exact State::zeroize used by Drop, before its
            // storage is released; no access after drop is needed.
            let state = derive.pending();
            state.zeroize();
            assert!(state.keyed.is_erased());
            assert!(state.ssid.is_empty());
            assert!(state.derived.is_erased());
            assert_eq!(state.first, [0; 5]);
            assert_eq!((state.round.0.start, state.round.0.end), (0, 0));
            derive.zeroize();
            assert!(matches!(derive.work, Work::Over));
        }
    }

    /// A stop at the beginning gives no derivation; one at a turn ends it, erased.
    #[test]
    fn a_stop_ends_the_derivation_and_leaves_nothing_of_it() {
        assert!(matches!(
            PmkDerivation::new(b"password", b"salt", &mut refusing(0)),
            Err(PskDerivationError::Engine(EngineStopped))
        ));
        for turns in [0, 1, 256, 300] {
            let mut engines = refusing(1 + turns);
            let mut derive = PmkDerivation::new(b"password", b"salt", &mut engines).unwrap();
            for _ in 0..turns {
                assert!(matches!(
                    derive.step(rounds(16), &mut engines),
                    Ok(PmkProgress::Going)
                ));
            }
            assert!(matches!(
                derive.step(rounds(16), &mut engines),
                Err(EngineStopped)
            ));
            assert!(matches!(derive.work, Work::Over));
            assert!(matches!(
                derive.step(rounds(16), &mut refusing(9)),
                Ok(PmkProgress::Over)
            ));
        }
    }

    #[test]
    fn invalid_inputs_are_rejected_before_retaining_secrets() {
        for length in [0, 7, 64] {
            assert!(matches!(
                PmkDerivation::new(&[0; 64][..length], b"ssid", &mut software()),
                Err(PskDerivationError::InvalidPassphraseLength)
            ));
        }
        for length in [0, 33] {
            assert!(matches!(
                PmkDerivation::new(b"password", &[0; 33][..length], &mut software()),
                Err(PskDerivationError::InvalidSsidLength)
            ));
        }
    }
}
