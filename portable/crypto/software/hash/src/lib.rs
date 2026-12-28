#![no_std]
#![forbid(unsafe_code)]

//! The RustCrypto compressions of SHA-1 and SHA-256 as a hash engine
//! (`oer_portable_crypto_contracts_engine::hash::HashEngine`): [`SoftwareHash`]. It cannot stop (its
//! `Stop` is `Infallible`), so its callers have no engine error path. A composition that has no
//! accelerator, or a protocol's own software step, chooses it; nothing answers an
//! accelerator's stop with it.

use core::convert::Infallible;

use oer_portable_crypto_contracts_engine::hash::{
    BLOCK, BlockWords, Hash, HashEngine, HashRun, Origin, Sha1, Sha256, within_a_block,
};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// The RustCrypto compressions. It holds nothing between runs.
pub struct SoftwareHash;

/// The block of one run, zeros at first, erased on drop.
#[derive(Default, Zeroize, ZeroizeOnDrop)]
pub struct SoftwareRun(BlockWords);

impl<H: Hash> HashEngine<H> for SoftwareHash
where
    SoftwareRun: HashRun<H, Stop = Infallible>,
{
    type Stop = Infallible;
    type Run<'a> = SoftwareRun;

    fn with_run<'a, T>(
        &'a mut self,
        body: impl FnOnce(&mut Self::Run<'a>) -> T,
    ) -> Result<T, Infallible> {
        Ok(body(&mut SoftwareRun::default()))
    }
}

impl SoftwareRun {
    fn write_first<const N: usize>(&mut self, first: &[u32; N]) {
        const { within_a_block::<N>() }
        for (word, value) in self.0.iter_mut().zip(first) {
            *word = *value;
        }
    }

    /// The block from `origin` by `compress`, which has the standard's words: `initial` is
    /// theirs too.
    fn hash<const W: usize>(
        &self,
        origin: Origin<'_, [u32; W]>,
        state: &mut [u32; W],
        initial: &[u32; W],
        compress: impl FnOnce(&mut [u32; W], &[u8; BLOCK]),
    ) {
        match origin {
            Origin::Initial => *state = *initial,
            Origin::Given(from) => {
                for (word, value) in state.iter_mut().zip(from) {
                    *word = u32::from_be_bytes(value.to_le_bytes());
                }
            }
            Origin::InPlace => turn(state),
        }
        let mut octets = [0; BLOCK];
        for (octet, value) in octets
            .iter_mut()
            .zip(self.0.iter().flat_map(|word| word.to_le_bytes()))
        {
            *octet = value;
        }
        compress(state, &octets);
        octets.zeroize();
        turn(state);
    }
}

/// A state between the standard's words, big-endian, and the contract's.
fn turn(state: &mut [u32]) {
    for word in state {
        *word = word.swap_bytes();
    }
}

impl HashRun<Sha1> for SoftwareRun {
    type Stop = Infallible;

    fn write<const N: usize>(&mut self, first: &[u32; N]) {
        self.write_first(first);
    }

    fn compress(
        &mut self,
        origin: Origin<'_, [u32; 5]>,
        state: &mut [u32; 5],
    ) -> Result<(), Infallible> {
        // SOURCE: FIPS 180-4, 5.3.1.
        const INITIAL: [u32; 5] = [
            0x6745_2301,
            0xefcd_ab89,
            0x98ba_dcfe,
            0x1032_5476,
            0xc3d2_e1f0,
        ];
        self.hash(origin, state, &INITIAL, |state, block| {
            sha1::compress(state, core::slice::from_ref(block.into()));
        });
        Ok(())
    }
}

impl HashRun<Sha256> for SoftwareRun {
    type Stop = Infallible;

    fn write<const N: usize>(&mut self, first: &[u32; N]) {
        self.write_first(first);
    }

    fn compress(
        &mut self,
        origin: Origin<'_, [u32; 8]>,
        state: &mut [u32; 8],
    ) -> Result<(), Infallible> {
        // SOURCE: FIPS 180-4, 5.3.3.
        const INITIAL: [u32; 8] = [
            0x6a09_e667,
            0xbb67_ae85,
            0x3c6e_f372,
            0xa54f_f53a,
            0x510e_527f,
            0x9b05_688c,
            0x1f83_d9ab,
            0x5be0_cd19,
        ];
        self.hash(origin, state, &INITIAL, |state, block| {
            sha2::compress256(state, core::slice::from_ref(block.into()));
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
