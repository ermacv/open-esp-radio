//! The MAC's first interrupt bank as a device model for the journal of register accesses: a cause
//! that rose stands in `RAW` until its bit is stored into `CLEAR`, and shows in `STATUS` with its
//! enable. Over `rest`, the answers of every other word.
//!
//! `HW_WIFIMAC_INTERRUPT_RAW_IS_WRITTEN_20261225`: a store into `RAW` is the word's new value, and a
//! raised cause shows in `STATUS` with its enable. `HW_WIFIMAC_INTERRUPT_CLEAR_AT_ONCE_20261225`: a
//! cleared cause is down at the first read behind the clear.
//!
//! What raises a cause is the test's lever. The model does not have the bits that take no store, nor
//! the few that rise by themselves again and again.

use core::cell::Cell;

use oer_ip_espressif_wifi_mac_block::registers::{clear, enable, raw, status};
use oer_portable_machine_model::{Answers, Read, Region, Write, offset};

/// The bank's own words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Bank {
    /// No device answers: each word holds what was written into it.
    AsWritten,
    /// The device answers.
    Stands { raised: u32, enabled: u32 },
}

/// The first interrupt bank over `rest`.
#[derive(Debug)]
pub struct MacInterruptBank<A> {
    /// The block's region in the journal.
    region: Region,
    bank: Cell<Bank>,
    /// What rises right behind the next clear.
    behind: Cell<u32>,
    /// The answers of the words that it does not own.
    pub rest: A,
}

impl<A> MacInterruptBank<A> {
    /// A bank as the MAC's reset leaves it, its block at `region`: nothing raised, nothing enabled.
    pub const fn at_reset(region: Region, rest: A) -> Self {
        Self::of(
            region,
            Bank::Stands {
                raised: 0,
                enabled: 0,
            },
            rest,
        )
    }

    /// No bank: for a run that asks what was written and nothing else.
    pub const fn as_written(region: Region, rest: A) -> Self {
        Self::of(region, Bank::AsWritten, rest)
    }

    const fn of(region: Region, bank: Bank, rest: A) -> Self {
        Self {
            region,
            bank: Cell::new(bank),
            behind: Cell::new(0),
            rest,
        }
    }

    /// The causes of `causes` rise.
    pub fn raise(&self, causes: u32) {
        let (raised, enabled) = self.words();
        self.stands(raised | causes, enabled);
    }

    /// The causes of `causes` rise right behind the next clear.
    pub fn raise_behind_a_clear(&self, causes: u32) {
        self.behind.set(causes);
    }

    /// The causes of `causes` are enabled, and no other.
    pub fn enable(&self, causes: u32) {
        let (raised, _) = self.words();
        self.stands(raised, causes);
    }

    /// Whether the bank raises the MAC's interrupt source.
    pub fn is_up(&self) -> bool {
        let (raised, enabled) = self.words();
        raised & enabled != 0
    }

    fn words(&self) -> (u32, u32) {
        match self.bank.get() {
            Bank::AsWritten => (0, 0),
            Bank::Stands { raised, enabled } => (raised, enabled),
        }
    }

    fn stands(&self, raised: u32, enabled: u32) {
        self.bank.set(Bank::Stands { raised, enabled });
    }
}

impl<A: Answers> Answers for MacInterruptBank<A> {
    fn kept(&self, write: &Write) -> u32 {
        self.rest.kept(write)
    }

    fn written(&self, write: &Write) {
        if write.region == self.region
            && let Bank::Stands { raised, enabled } = self.bank.get()
        {
            let (raised, enabled) = match write.offset {
                at if at == offset!(enable::OFFSET) => (raised, write.word),
                at if at == offset!(raw::OFFSET) => (write.word, enabled),
                at if at == offset!(clear::OFFSET) => {
                    (raised & !write.word | self.behind.take(), enabled)
                }
                _ => (raised, enabled),
            };
            self.stands(raised, enabled);
        }
        self.rest.written(write);
    }

    fn answer(&self, read: &Read) -> u32 {
        let word = self.rest.answer(read);
        match self.bank.get() {
            Bank::Stands { raised, enabled } if read.region == self.region => {
                if read.offset == offset!(raw::OFFSET) {
                    raised
                } else if read.offset == offset!(status::OFFSET) {
                    raised & enabled
                } else {
                    word
                }
            }
            _ => word,
        }
    }
}
