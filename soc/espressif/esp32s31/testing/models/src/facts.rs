//! What the chip's facts say of each word: where a block's memory begins in a test, and what a write
//! of it leaves.

use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write};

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

/// The models `A` on this chip: each block begins from its facts.
#[derive(Clone, Copy, Debug, Default)]
pub struct OnChip<A>(pub A);

impl<A: Answers> Answers for OnChip<A> {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.0.read(block, read);
    }
    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.0.written(block, write);
    }
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        of(region)
    }
    fn resets(&self, write: &Write) -> &'static [Region] {
        self.0.resets(write)
    }
    fn reset(&self, region: Region, block: &mut BlockWords<'_>) {
        self.0.reset(region, block);
    }
}
