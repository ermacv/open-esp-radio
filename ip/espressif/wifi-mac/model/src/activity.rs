//! The MAC's activity as a device model for the journal of register
//! accesses: `CONTROL`'s activity field reads busy from the MAC's stop
//! request until a time the test gives, over `rest`, the answers of every
//! other word.
//!
//! How long the MAC stays busy is the test's to say; [`IDLE_BEHIND_A_STOP`] is
//! what a board took at the most. Its reset ends the request and the activity.

use core::cell::Cell;

use oer_ip_espressif_wifi_mac_block::registers::control;
use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, Read, Region, RunDuration, RunInstant, Write, offset,
};
use oer_portable_values_address_space::Offset;

/// The longest that a MAC with a frame on the air took to go idle behind its stop request, rounded up:
/// 4.3 us over 1 000 stops, where 2.2 was the usual.
///
/// SOURCE: HW_WIFIMAC_STOP_CUTS_TX_20261118.
pub const IDLE_BEHIND_A_STOP: RunDuration = RunDuration::from_micros(5);

/// How long the MAC stays busy after its stop request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BusyFor {
    /// Until this long after the request.
    Time(RunDuration),
    /// For good.
    Ever,
}

/// The MAC's activity over `rest`.
#[derive(Debug)]
pub struct MacActivityModel<A> {
    busy: Cell<BusyFor>,
    /// `CONTROL`'s bits that read set while it is busy.
    states: u32,
    requested: Cell<Option<RunInstant>>,
    /// The block's region in the journal.
    region: Region,
    /// The answers of the words the model does not own.
    pub rest: A,
}

impl<A> MacActivityModel<A> {
    /// A MAC busy for `busy` after each request, its block at `region`, every bit of its activity
    /// set meanwhile.
    pub const fn new(region: Region, busy: BusyFor, rest: A) -> Self {
        Self::busy_by(region, busy, control::ACTIVE_STATE_MASK, rest)
    }

    /// The same, `states` of `CONTROL` alone set meanwhile: for a test that gives the bits itself,
    /// so that a field too narrow in the facts does not read idle on both sides.
    pub const fn busy_by(region: Region, busy: BusyFor, states: u32, rest: A) -> Self {
        Self {
            busy: Cell::new(busy),
            states,
            requested: Cell::new(None),
            region,
            rest,
        }
    }

    /// Busy for `busy` from here on, after a request too that stands.
    pub fn stay(&self, busy: BusyFor) {
        self.busy.set(busy);
    }

    fn is_control(&self, region: Region, at: u32) -> bool {
        region == self.region && at / 4 == offset!(control::OFFSET).get() / 4
    }

    fn is_busy(&self, now: RunInstant) -> bool {
        self.requested
            .get()
            .is_some_and(|at| match self.busy.get() {
                BusyFor::Ever => true,
                BusyFor::Time(span) => now
                    .checked_duration_since(at)
                    .is_some_and(|passed| passed < span),
            })
    }
}

impl<A: Answers> Answers for MacActivityModel<A> {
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
            self.requested.set(None);
        }
        self.rest.reset(region, block);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if self.is_control(write.region, write.offset.get()) {
            let asked = write.word & control::RX_BLOCK_MASK != 0;
            self.requested.set(match self.requested.get() {
                Some(at) if asked => Some(at),
                _ => asked.then_some(write.now),
            });
        }
        self.rest.written(block, write);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.rest.read(block, read);
        if !self.is_control(read.region, read.offset.get()) {
            return;
        }
        let states = match self.is_busy(read.now) {
            true => self.states,
            false => 0,
        };
        block.put(
            read.offset,
            control::ACTIVE_STATE_MASK | self.states,
            states,
        );
    }
}
