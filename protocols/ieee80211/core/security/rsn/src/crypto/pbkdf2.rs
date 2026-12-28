//! Bounded PBKDF2-HMAC-SHA1 work for the WPA2 passphrase mapping.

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
    keyed: Keyed,
    ssid: heapless::Vec<u8, PSK_SSID_MAX_LEN, u8>,
    previous: Chaining,
    sum: Chaining,
    first: Chaining,
    #[zeroize(skip)]
    block: Block,
    round: Rounds,
}

/// SHA-1's state between two blocks of a message, and its digest behind the last (FIPS 180-4, 6.1).
type Chaining = [u32; 5];
/// A block of SHA-1's message.
type MessageBlock = [u8; 64];

/// The compression of SHA-1: the state and the block that enters it.
fn sha1(state: &mut Chaining, block: &MessageBlock) {
    ::sha1::compress(state, core::slice::from_ref(block.into()));
}

/// HMAC-SHA1 under one password, its key's part done: the states of the inner and of the outer
/// hash behind their pads, which every message begins from (RFC 2104, 4).
#[derive(Zeroize, ZeroizeOnDrop)]
struct Keyed {
    inner: Chaining,
    outer: Chaining,
}

impl Keyed {
    /// SOURCE: FIPS 180-4, 5.3.1.
    const INITIAL: Chaining = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];

    /// Under `password`, which its type keeps shorter than a block: no longer key is hashed first.
    fn new(
        password: &heapless::Vec<u8, PSK_PASSPHRASE_MAX_LEN, u8>,
        mut compress: impl FnMut(&mut Chaining, &MessageBlock),
    ) -> Self {
        // SOURCE: RFC 2104, 2: `ipad` and `opad`.
        let [inner, outer] = [0x36, 0x5c].map(|pad| {
            let mut block = [pad; 64];
            for (octet, key) in block.iter_mut().zip(password) {
                *octet ^= *key;
            }
            let mut state = Self::INITIAL;
            compress(&mut state, &block);
            block.zeroize();
            state
        });
        Self { inner, outer }
    }

    /// The code of `message`, which is one block with its padding: two compressions.
    fn mac(
        &self,
        message: Message<'_>,
        mut compress: impl FnMut(&mut Chaining, &MessageBlock),
    ) -> Chaining {
        let mut inner = self.inner;
        let mut block = message.last_block();
        compress(&mut inner, &block);
        let mut code = self.outer;
        // The inner digest takes the message's place, so one erasure is of both.
        block = Message::Digest(&inner).last_block();
        compress(&mut code, &block);
        block.zeroize();
        inner.zeroize();
        code
    }
}

/// What stands behind a pad: each fits one block with its padding.
enum Message<'a> {
    /// The salt and the block's number, of the first round.
    Salt(&'a heapless::Vec<u8, PSK_SSID_MAX_LEN, u8>, BlockIndex),
    /// A digest: of the round before, or of the inner hash.
    Digest(&'a Chaining),
}

const _: () = if PSK_SSID_MAX_LEN + 4 + 1 + 8 > 64 {
    panic!("the salt, its number and the padding fit a block");
};

impl Message<'_> {
    /// It as the last block of a hash whose first block is a pad: its octets, the padding's one
    /// bit, zeros, and the length of both in bits (FIPS 180-4, 5.1.1).
    fn last_block(&self) -> MessageBlock {
        match self {
            Self::Salt(salt, number) => {
                let mut block = [0; 64];
                for (octet, value) in block
                    .iter_mut()
                    .zip(salt.iter().chain(&number.to_bytes()).chain(&[0b1000_0000]))
                {
                    *octet = *value;
                }
                // `usize` is at most 64 bits on every target: the widening is lossless.
                LastBlock::from_bytes(block).with_length((salt.len() as u64).saturating_add(4))
            }
            Self::Digest([a, b, c, d, e]) => LastBlock::from_bytes([0; 64])
                .with_a(*a)
                .with_b(*b)
                .with_c(*c)
                .with_d(*d)
                .with_e(*e)
                .with_end(true)
                .with_length(20),
        }
        .to_bytes()
    }
}

impl LastBlock {
    /// With the length in bits of `octets` behind a pad.
    const fn with_length(self, octets: u64) -> Self {
        self.with_bits(octets.saturating_add(64).saturating_mul(8))
    }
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
        let mut password = heapless::Vec::from_slice(password)
            .map_err(|_| PskDerivationError::InvalidPassphraseLength)?;
        let ssid =
            heapless::Vec::from_slice(ssid).map_err(|_| PskDerivationError::InvalidSsidLength)?;
        let keyed = Keyed::new(&password, sha1);
        password.zeroize();
        Ok(Self {
            state: Some(State {
                keyed,
                ssid,
                previous: [0; 5],
                sum: [0; 5],
                first: [0; 5],
                block: Block::First,
                round: Rounds(0..PSK_PBKDF2_ITERATIONS),
            }),
        })
    }

    /// Returns the PMK once, after exactly 8192 steps. Afterwards this owner
    /// is erased and further steps do no work and return `None`.
    pub fn step(&mut self) -> Option<Pmk> {
        self.step_with(sha1)
    }

    fn step_with(&mut self, compress: impl FnMut(&mut Chaining, &MessageBlock)) -> Option<Pmk> {
        let result = self.state.as_mut()?.advance(compress);
        if result.is_some() {
            self.zeroize();
        }
        result
    }
}

impl State {
    fn advance(&mut self, compress: impl FnMut(&mut Chaining, &MessageBlock)) -> Option<Pmk> {
        // One round a call, also when a block finishes: no second block is
        // started in the same step.
        let round = self.round.0.next()?;
        let message = if round == 0 {
            Message::Salt(
                &self.ssid,
                BlockIndex::from_bytes([0; 4]).with_value(self.block.number()),
            )
        } else {
            Message::Digest(&self.previous)
        };
        self.previous = self.keyed.mac(message, compress);
        for (sum, word) in self.sum.iter_mut().zip(self.previous) {
            *sum ^= word;
        }
        if !self.round.0.is_empty() {
            return None;
        }
        match self.block {
            Block::First => {
                self.first = self.sum;
                self.block = Block::Second;
                self.round = Rounds(0..PSK_PBKDF2_ITERATIONS);
                self.sum.zeroize();
                self.previous.zeroize();
                None
            }
            Block::Second => {
                let ([a, b, c, d, e], [f, g, h, _, _]) = (self.first, self.sum);
                Some(Pmk(Derived::from_bytes([0; 32])
                    .with_a(a)
                    .with_b(b)
                    .with_c(c)
                    .with_d(d)
                    .with_e(e)
                    .with_f(f)
                    .with_g(g)
                    .with_h(h)
                    .to_bytes()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::Sha1;

    #[test]
    fn rfc6070_and_another_implementation_agree_at_two_compressions_a_step() {
        // RFC 6070 section 2, c=4096. WPA2 requests 32 bytes; the RFC's
        // 20-byte result is the prefix of the same PBKDF2 stream.
        let mut derive = PmkDerivation::new(b"password", b"salt").unwrap();
        for step in 1..=8192 {
            let mut calls = 0;
            let result = derive.step_with(|state, block| {
                calls += 1;
                sha1(state, block);
            });
            assert_eq!(calls, 2, "an HMAC whose pads are behind it");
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
                ::pbkdf2::pbkdf2_hmac::<Sha1>(b"password", b"salt", 4096, &mut previous);
                assert_eq!(result.0, previous);
            }
        }
        assert!(derive.state.is_none());
        assert!(
            derive
                .step_with(|_, _| panic!("finished work compressed"))
                .is_none()
        );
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
            assert!(state.advance(sha1).is_none());
            state.round = Rounds(0..1);
            let mut expected = [0; 32];
            ::pbkdf2::pbkdf2_hmac::<Sha1>(password, ssid, 1, &mut expected);
            assert_eq!(state.advance(sha1).unwrap().0, expected);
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
            assert_eq!((state.keyed.inner, state.keyed.outer), ([0; 5], [0; 5]));
            assert!(state.ssid.is_empty());
            assert_eq!(state.previous, [0; 5]);
            assert_eq!(state.sum, [0; 5]);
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

oer_portable_values_wire::bitfield! {
    /// PBKDF2's block index INT(i): a four-octet big-endian integer.
    /// SOURCE: RFC 8018, 5.2 (PBKDF2, step 3).
    struct BlockIndex[4] (big) {
        value, with_value: {u32} = 0..32;
    }
}

oer_portable_values_wire::bitfield! {
    /// The last block of a hash over a digest of SHA-1: its five words, the bit that ends the
    /// message, and the message's length.
    /// SOURCE: FIPS 180-4, 5.1.1.
    struct LastBlock[64] (big) {
        _a, with_a: {u32} = 480..512;
        _b, with_b: {u32} = 448..480;
        _c, with_c: {u32} = 416..448;
        _d, with_d: {u32} = 384..416;
        _e, with_e: {u32} = 352..384;
        _end, with_end: bool = 351..352;
        _bits, with_bits: {u64} = 0..64;
    }
}

oer_portable_values_wire::bitfield! {
    /// The derived key's 32 octets, of the two blocks' words.
    /// SOURCE: RFC 8018, 5.2 (PBKDF2, step 4).
    struct Derived[32] (big) {
        _a, with_a: {u32} = 224..256;
        _b, with_b: {u32} = 192..224;
        _c, with_c: {u32} = 160..192;
        _d, with_d: {u32} = 128..160;
        _e, with_e: {u32} = 96..128;
        _f, with_f: {u32} = 64..96;
        _g, with_g: {u32} = 32..64;
        _h, with_h: {u32} = 0..32;
    }
}
