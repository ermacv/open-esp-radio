//! What the chip's facts say of each word: where a block's memory begins in a test, and what a write
//! of it leaves.

use alloc::vec::Vec;

use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write};
use oer_portable_values_address_space::Offset;

include!(concat!(env!("OUT_DIR"), "/words.rs"));

/// What the facts say of the block at `region`; none for a region of no instance.
pub fn of(region: Region) -> Option<&'static BlockFacts> {
    let at = BLOCKS
        .binary_search_by_key(&region.base().get(), |(base, _)| *base)
        .ok()?;
    BLOCKS.get(at).map(|(_, facts)| facts)
}

/// The chip's blocks with no device behind them: each begins from its facts, and holds what is written
/// where they say that a write reaches.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FromFacts;

impl Answers for FromFacts {
    fn read(&self, _block: &mut BlockWords<'_>, _read: &Read) {}
    fn written(&self, _block: &mut BlockWords<'_>, _write: &Write) {}
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        of(region)
    }
}

/// The words of the block at `region` as its reset leaves them, by the facts: zero in the bits whose value
/// they do not give.
pub fn at_reset(region: Region) -> Vec<u32> {
    (0..region.bytes().div_ceil(4))
        .map(|index| {
            let offset = Offset::of_usize(index.saturating_mul(4));
            of(region)
                .zip(offset)
                .map_or(0, |(facts, offset)| facts.at_reset(offset))
        })
        .collect()
}
