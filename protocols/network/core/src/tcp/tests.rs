//! What both stores' tests share: a stream whose octets tell where they
//! are, a pool of their own, and chance that comes the same each time.

extern crate std;

use std::boxed::Box;

use oer_protocols_network_wire::tcp::{SequenceNumber, Span};

use crate::{BlockPlace, Brand, NetworkClaim, Pool, claim};

/// The streams begin here, so that every test crosses the circle's seam.
pub const FIRST: u32 = 0xFFFF_FFF9;

/// The number of the stream's octet `at`.
pub fn number(at: usize) -> SequenceNumber {
    SequenceNumber::new(FIRST.wrapping_add(at as u32))
}

pub fn span(octets: usize) -> Span {
    Span::up_to(octets)
}

/// The stream's octet `at`: no shift of up to 256 reads as the stream.
pub fn octet(at: usize) -> u8 {
    (at as u8)
        .wrapping_mul(37)
        .wrapping_add((at >> 8) as u8 ^ 11)
}

pub fn octets(from: usize, to: usize) -> std::vec::Vec<u8> {
    (from..to).map(octet).collect()
}

/// The pool of `right`'s brand, over storage of its own.
pub fn pool<B: Brand, const SIZE: usize, const N: usize>(
    right: NetworkClaim<B>,
) -> Pool<'static, B, SIZE, N> {
    let storage = Box::leak(Box::new([const { BlockPlace::<SIZE>::uninit() }; N]));
    claim(right, storage).0
}

/// SplitMix64, by its published constants.
pub struct Chance(pub u64);

impl Chance {
    pub fn below(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((mixed ^ (mixed >> 31)) >> 8) as usize % bound
    }
}
