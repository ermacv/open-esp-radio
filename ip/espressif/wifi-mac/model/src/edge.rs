//! The MAC's ready edge as a device model for the journal of register accesses: `READY` of the cold
//! handshake's word stands when the test says that the MAC starts, over `rest`, the answers of every
//! other word.
//!
//! The model is made up for the tests: how long a MAC takes to its edge is the test's lever, and it
//! asks nothing of what was written before. Its edge stands on, where a board's READY and REQUEST
//! read 0 once the start is over (HW_WIFIMAC_WORDS_OF_THREE_RUNS_20261227); nothing of ours reads them then.

use core::cell::Cell;

use oer_ip_espressif_wifi_mac_block::registers::cold_handshake_control;
use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write, offset};
use oer_portable_values_address_space::Offset;

/// The ready edge over `rest`.
#[derive(Debug)]
pub struct MacReadyEdge<A> {
    /// The block's region in the journal.
    region: Region,
    stands: Cell<bool>,
    /// The answers of the words that it does not own.
    pub rest: A,
}

impl<A> MacReadyEdge<A> {
    /// A MAC whose edge is there as it is asked for, its block at `region`.
    pub const fn new(region: Region, rest: A) -> Self {
        Self {
            region,
            stands: Cell::new(true),
            rest,
        }
    }

    /// Whether the edge stands from here on.
    pub fn stands(&self, stands: bool) {
        self.stands.set(stands);
    }
}

impl<A: Answers> Answers for MacReadyEdge<A> {
    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        self.rest.facts(region)
    }

    fn lost_with_the_clock_shut(&self, region: Region, offset: Offset) -> bool {
        self.rest.lost_with_the_clock_shut(region, offset)
    }

    fn resets(&self, write: &Write) -> &'static [Region] {
        self.rest.resets(write)
    }

    fn reset(&self, region: Region, block: &mut BlockWords<'_>) {
        self.rest.reset(region, block);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.rest.written(block, write);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.rest.read(block, read);
        if read.region == self.region && read.offset == offset!(cold_handshake_control::OFFSET) {
            let ready = match self.stands.get() {
                true => cold_handshake_control::READY_MASK,
                false => 0,
            };
            block.put(read.offset, cold_handshake_control::READY_MASK, ready);
        }
    }
}
