//! The host's own curve and AES: random operands and what they give.

use core::ops::{Add, Mul, Neg};

use aes::cipher::{BlockEncrypt as _, KeyInit as _};
use oer_hil_services_ecc_facts::{HashKind, Number, Parity};
use p256::{
    AffinePoint, FieldBytes, FieldElement, ProjectivePoint, Scalar,
    elliptic_curve::{
        PrimeField as _,
        generic_array::GenericArray,
        hash2curve::{FromOkm as _, MapToCurve as _},
        ops::Reduce as _,
        point::DecompressPoint as _,
        sec1::ToEncodedPoint as _,
        subtle::Choice,
    },
};

pub const ZERO: Number = [0; 8];
pub const ONE: Number = [1, 0, 0, 0, 0, 0, 0, 0];

/// p. SOURCE: NIST SP 800-186, 3.2.1.3.
pub const PRIME: Number = [
    0xffff_ffff,
    0xffff_ffff,
    0xffff_ffff,
    0,
    0,
    0,
    1,
    0xffff_ffff,
];
/// n. SOURCE: NIST SP 800-186, 3.2.1.3.
pub const ORDER: Number = [
    0xfc63_2551,
    0xf3b9_cac2,
    0xa717_9e84,
    0xbce6_faad,
    0xffff_ffff,
    0xffff_ffff,
    0,
    0xffff_ffff,
];

fn octets(number: &Number) -> FieldBytes {
    let mut octets = FieldBytes::default();
    for (octet, given) in octets
        .iter_mut()
        .zip(number.iter().rev().flat_map(|word| word.to_be_bytes()))
    {
        *octet = given;
    }
    octets
}

fn number(octets: &FieldBytes) -> Number {
    let mut octets = octets.iter();
    let mut number = ZERO;
    for word in number.iter_mut().rev() {
        *word = octets
            .by_ref()
            .take(4)
            .fold(0, |word, octet| (word << 8) | u32::from(*octet));
    }
    number
}

/// `number` + 1; its operand is below 2^256 - 1.
pub fn plus_one(number: &Number) -> Number {
    let mut carry = true;
    number.map(|word| {
        let (word, over) = word.overflowing_add(u32::from(carry));
        carry = over;
        word
    })
}

/// `number` - 1; its operand is not zero.
pub fn minus_one(number: &Number) -> Number {
    let mut borrow = true;
    number.map(|word| {
        let (word, over) = word.overflowing_sub(u32::from(borrow));
        borrow = over;
        word
    })
}

/// The field element of a number below p; zero for another one, which no
/// caller has.
fn element(number: &Number) -> FieldElement {
    Option::from(FieldElement::from_bytes(&octets(number))).unwrap_or(FieldElement::ZERO)
}

/// a b modulo p.
pub fn product(a: &Number, b: &Number) -> Number {
    number(&element(a).multiply(&element(b)).to_bytes())
}

/// a / b modulo p; zero for a b of zero.
pub fn quotient(a: &Number, b: &Number) -> Number {
    let inverse: Option<FieldElement> = element(b).invert().into();
    number(
        &element(a)
            .multiply(&inverse.unwrap_or(FieldElement::ZERO))
            .to_bytes(),
    )
}

/// a^((p + 1) / 4) modulo p, a root or not.
pub fn root(a: &Number) -> Number {
    // (p + 1) / 4, the least significant limb first.
    const EXPONENT: [u64; 4] = [0, 0x4000_0000, 0x4000_0000_0000_0000, 0x3fff_ffff_c000_0000];
    number(&element(a).pow_vartime(&EXPONENT).to_bytes())
}

/// A point that is not infinity.
#[derive(Clone, Copy)]
pub struct Point(ProjectivePoint);

impl Point {
    pub fn words(&self) -> (Number, Number) {
        let encoded = self.0.to_affine().to_encoded_point(false);
        let coordinate = |octets: Option<&FieldBytes>| octets.map_or(ZERO, number);
        (coordinate(encoded.x()), coordinate(encoded.y()))
    }

    pub fn times(&self, scalar: &Number) -> Self {
        Self(Mul::mul(self.0, reduced(scalar)))
    }

    pub fn plus(&self, other: &Self) -> Self {
        Self(Add::add(self.0, other.0))
    }

    pub fn negated(&self) -> Self {
        Self(Neg::neg(self.0))
    }

    /// The point a value of 48 octets is mapped to: the crate's own map
    /// (RFC 9380, 6.6.3, P-256's Z), which shares no code with the image's.
    pub fn mapped(value: &[u32; 12]) -> Self {
        let mut octets = GenericArray::default();
        for (octet, given) in octets
            .iter_mut()
            .zip(value.iter().rev().flat_map(|word| word.to_be_bytes()))
        {
            *octet = given;
        }
        Self(FieldElement::from_okm(&octets).map_to_curve())
    }

    /// The point of `x` whose y has the parity, if there is one.
    pub fn decompressed(x: &Number, parity: Parity) -> Option<Self> {
        let odd = Choice::from(u8::from(parity == Parity::Odd));
        AffinePoint::decompress(&octets(x), odd)
            .into_option()
            .map(|point: AffinePoint| Self(point.into()))
    }

    /// The point of two coordinates on the curve.
    pub fn of(x: &Number, y: &Number) -> Option<Self> {
        use p256::{EncodedPoint, elliptic_curve::sec1::FromEncodedPoint as _};
        let encoded = EncodedPoint::from_affine_coordinates(&octets(x), &octets(y), false);
        Option::from(AffinePoint::from_encoded_point(&encoded))
            .map(|point: AffinePoint| Self(point.into()))
    }
}

fn reduced(scalar: &Number) -> Scalar {
    Scalar::reduce_bytes(&octets(scalar))
}

/// The run's operands, the same each run: SplitMix64 over a counter.
pub struct Draw(u64);

impl Draw {
    pub const fn new() -> Self {
        Self(0x6f65_7231_3871_3131)
    }

    fn word(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let [.., a, b, c, d] = (mixed ^ (mixed >> 31)).to_le_bytes();
        u32::from_le_bytes([a, b, c, d])
    }

    /// A scalar from 1 to n - 1.
    pub fn scalar(&mut self) -> Number {
        loop {
            let scalar = number(&reduced(&core::array::from_fn(|_| self.word())).to_repr());
            if scalar != ZERO {
                return scalar;
            }
        }
    }

    pub fn point(&mut self) -> Point {
        Point(ProjectivePoint::GENERATOR).times(&self.scalar())
    }

    /// A value for a map.
    pub fn value(&mut self) -> [u32; 12] {
        core::array::from_fn(|_| self.word())
    }

    /// Any number of 256 bits.
    pub fn number(&mut self) -> Number {
        core::array::from_fn(|_| self.word())
    }

    pub fn block(&mut self) -> [u32; 4] {
        core::array::from_fn(|_| self.word())
    }

    pub fn message(&mut self) -> [u32; 16] {
        self.words()
    }

    pub fn words<const N: usize>(&mut self) -> [u32; N] {
        core::array::from_fn(|_| self.word())
    }
}

/// `block` under `key`, `times` over; both as the accelerator's words, the
/// first octet the least significant of the first word.
pub fn encrypted(key: [u32; 4], block: [u32; 4], times: u16) -> [u32; 4] {
    let bytes = |words: [u32; 4]| {
        let mut bytes = [0; 16];
        for (byte, given) in bytes
            .iter_mut()
            .zip(words.into_iter().flat_map(u32::to_le_bytes))
        {
            *byte = given;
        }
        bytes
    };
    let cipher = aes::Aes128::new(&bytes(key).into());
    let mut block = aes::Block::from(bytes(block));
    for _ in 0..times {
        cipher.encrypt_block(&mut block);
    }
    let mut bytes = block.iter().rev();
    let mut words = [0; 4];
    for word in words.iter_mut().rev() {
        *word = bytes
            .by_ref()
            .take(4)
            .fold(0, |word, byte| (word << 8) | u32::from(*byte));
    }
    words
}

/// The state behind `times` equal blocks, as the accelerator's words, the first octet the least
/// significant of the first. SHA-1 has five of them.
pub fn hashed(kind: HashKind, block: [u32; 16], times: u16) -> Vec<u32> {
    let mut octets = [0; 64];
    for (octet, given) in octets
        .iter_mut()
        .zip(block.into_iter().flat_map(u32::to_le_bytes))
    {
        *octet = given;
    }
    let blocks = vec![octets.into(); times.into()];
    // SOURCE: FIPS 180-4, 5.3.1 and 5.3.3.
    let state: Vec<u32> = match kind {
        HashKind::Sha1 => {
            let mut state = [
                0x6745_2301,
                0xefcd_ab89,
                0x98ba_dcfe,
                0x1032_5476,
                0xc3d2_e1f0,
            ];
            sha1::compress(&mut state, &blocks);
            state.to_vec()
        }
        HashKind::Sha256 => {
            let mut state = [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ];
            sha2::compress256(&mut state, &blocks);
            state.to_vec()
        }
    };
    state.into_iter().map(u32::swap_bytes).collect()
}

/// The words of the last of `times` rounds, each a block behind each of `states`: the words of the
/// one before and `tail`. All as the accelerator's words.
pub fn rounds(states: [[u32; 5]; 2], first: [u32; 5], tail: [u32; 11], times: u16) -> [u32; 5] {
    let mut words = first;
    for _ in 0..times {
        for state in states {
            let mut block = [0; 64];
            for (octet, given) in block
                .iter_mut()
                .zip(words.into_iter().chain(tail).flat_map(u32::to_le_bytes))
            {
                *octet = given;
            }
            let mut state = state.map(u32::swap_bytes);
            sha1::compress(&mut state, &[block.into()]);
            words = state.map(u32::swap_bytes);
        }
    }
    words
}

/// The key of `password` for the network `ssid` as WPA2 maps it, and the code of the SSID under the
/// password by HMAC-SHA-256. Both as the accelerator's words.
pub fn password_key(password: &[u8; 16], ssid: &[u8; 32]) -> ([u32; 8], [u32; 8]) {
    use hmac::Mac;
    let mut key = [0; 32];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, ssid, 4096, &mut key);
    let code = <hmac::Hmac<sha2::Sha256> as Mac>::new(&hmac_key(password).into())
        .chain_update(ssid)
        .finalize()
        .into_bytes();
    (as_words(key), as_words(code.into()))
}

/// `password` as the block that HMAC takes.
fn hmac_key(password: &[u8; 16]) -> [u8; 64] {
    let mut block = [0; 64];
    for (octet, value) in block.iter_mut().zip(password) {
        *octet = *value;
    }
    block
}

fn as_words(octets: [u8; 32]) -> [u32; 8] {
    let mut words = [0; 8];
    for (word, octets) in words.iter_mut().zip(octets.as_chunks().0) {
        *word = u32::from_le_bytes(*octets);
    }
    words
}
