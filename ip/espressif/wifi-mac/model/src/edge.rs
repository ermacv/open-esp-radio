//! The MAC's ready edge as a device model for the journal of register accesses: `READY` of the cold
//! handshake's word stands once its time has passed since the start was asked for, over `rest`, the
//! answers of every other word. Not before one was asked for, nor behind the MAC's reset until the next.
//!
//! No record says how long a MAC takes to its edge, so its length is made up for a test. The edge
//! stands on, where a board's READY and REQUEST read 0 once the start is over
//! (HW_WIFIMAC_WORDS_OF_THREE_RUNS_20261227); nothing of ours reads them then.

use core::cell::Cell;

use oer_ip_espressif_wifi_mac_block::registers::cold_handshake_control;
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, Read, Region, RunInstant, Write, host_idle::HostIdle, offset,
};
use oer_portable_values_address_space::Offset;

/// The ready edge over `rest`.
#[derive(Debug)]
pub struct MacReadyEdge<A> {
    /// The block's region in the journal.
    region: Region,
    comes: Cell<HostIdle>,
    /// When the start was asked for; none before and behind a reset.
    asked: Cell<Option<RunInstant>>,
    /// The answers of the words that it does not own.
    pub rest: A,
}

impl<A> MacReadyEdge<A> {
    /// A MAC whose edge comes as `comes` says of a command, the asking being one; its block at `region`.
    pub const fn new(region: Region, comes: HostIdle, rest: A) -> Self {
        Self {
            region,
            comes: Cell::new(comes),
            asked: Cell::new(None),
            rest,
        }
    }

    /// The edge comes as `comes` says from here on, to a start that was asked for too.
    pub fn comes(&self, comes: HostIdle) {
        self.comes.set(comes);
    }

    fn is_word(&self, region: Region, at: Offset) -> bool {
        region == self.region && at == offset!(cold_handshake_control::OFFSET)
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
        if region == self.region {
            self.asked.set(None);
        }
        self.rest.reset(region, block);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if self.is_word(write.region, write.offset) {
            let asks = write.word & cold_handshake_control::REQUEST_MASK != 0;
            self.asked
                .set(asks.then(|| self.asked.get().unwrap_or(write.now)));
        }
        self.rest.written(block, write);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.rest.read(block, read);
        if self.is_word(read.region, read.offset) {
            let asked = self.asked.get();
            let stands = asked.is_some() && self.comes.get().idle(read.now, asked);
            let ready = if stands {
                cold_handshake_control::READY_MASK
            } else {
                0
            };
            block.put(read.offset, cold_handshake_control::READY_MASK, ready);
        }
    }
}
