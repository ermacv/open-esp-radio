//! The MAC's first interrupt bank as a device model for the journal of register accesses: a cause
//! that rose stands in `RAW` until its bit is stored into `CLEAR`, and shows in `STATUS` with its
//! enable. Over `rest`, the answers of every other word.
//!
//! `HW_WIFIMAC_INTERRUPT_RAW_IS_WRITTEN_20261225`: a store into `RAW` is the word's new value, and a
//! raised cause shows in `STATUS` with its enable. `HW_WIFIMAC_INTERRUPT_CLEAR_AT_ONCE_20261225`: a
//! cleared cause is down at the first read behind the clear.
//!
//! The MAC's reset leaves nothing raised (`HW_WIFIMAC_WORDS_ABOUT_A_START_20261223`) and nothing enabled
//! (`HW_WIFIMAC_RESET_THEN_KEYS_ERASED_20261223`).
//!
//! What a PPDU for us raises as its units come ([`Ppdu`]) is the bank's to say, by the number that
//! `RX_CSI_CONTROL` has (`HW_WIFIMAC_RX_UNITS_PER_INTERRUPT_20261228`). What raises any other cause is
//! the test's lever. The model does not have the bits that take no store, nor
//! the few that rise by themselves again and again.

use core::cell::Cell;

use oer_ip_espressif_wifi_mac_block::registers::{clear, enable, raw, rx_csi_control, status};
use oer_portable_machine_model::{Answers, BlockFacts, BlockWords, Read, Region, Write, offset};
use oer_portable_values_address_space::Offset;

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
    /// How many units of a PPDU raise a receive, as stored last.
    units: Cell<u32>,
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
            units: Cell::new(0),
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

    /// A PPDU with units for us begins: it counts by the number that stands now.
    pub fn begins(&self) -> Ppdu {
        Ppdu {
            size: self.units.get().max(1),
            came: 0,
            told: 0,
        }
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

    /// The PPDUs from here on count by the number in `word`, `RX_CSI_CONTROL`.
    fn counts(&self, word: u32) {
        let units = word & rx_csi_control::RX_UNITS_PER_INTERRUPT_MASK;
        self.units
            .set(units >> rx_csi_control::RX_UNITS_PER_INTERRUPT_MASK.trailing_zeros());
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

/// A PPDU for us that is received: which causes rise as its units come and as it ends.
///
/// A lone unit is told of behind its answer alone, the least that was seen. Not modelled: the PPDUs
/// that nobody answers, whose causes rise as they land.
#[derive(Debug)]
#[must_use = "a PPDU ends"]
pub struct Ppdu {
    /// The number that stood as it began.
    size: u32,
    came: u32,
    /// How many of those a receive told of.
    told: u32,
}

impl Ppdu {
    /// Another unit lies in the ring, and it is not the last: the causes that rise.
    pub fn lands(&mut self) -> u32 {
        self.came = self.came.saturating_add(1);
        if !self.came.is_multiple_of(self.size) {
            return 0;
        }
        self.told = self.came;
        status::RX_SUCCESS_MASK | status::RX_ASSOCIATED_AUXILIARY_24_MASK
    }

    /// The last unit lies in the ring: the causes that rise, and those behind the answer.
    pub fn lands_last(mut self) -> [u32; 2] {
        let counted = self.lands();
        let aggregate = match self.came > 1 && self.size > 1 {
            true => status::RX_SUCCESS_MASK | status::RX_ASSOCIATED_AUXILIARY_24_MASK,
            false => counted,
        };
        [
            aggregate | status::RX_ASSOCIATED_AUXILIARY_5_MASK,
            status::RX_SUCCESS_MASK,
        ]
    }

    /// It ends, and its last unit was lost: the causes that rise. SOURCE:
    /// `HW_WIFIMAC_RECEIVE_BY_5_AND_24_20261229`.
    pub const fn ends_without_its_last(self) -> u32 {
        match self.told == self.came {
            true => 0,
            false => status::RX_SUCCESS_MASK | status::RX_ASSOCIATED_AUXILIARY_24_MASK,
        }
    }
}

impl<A: Answers> Answers for MacInterruptBank<A> {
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
            if self.bank.get() != Bank::AsWritten {
                self.stands(0, 0);
            }
            self.behind.set(0);
            self.counts(block.word(offset!(rx_csi_control::OFFSET)));
        }
        self.rest.reset(region, block);
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if write.region == self.region && write.offset == offset!(rx_csi_control::OFFSET) {
            self.counts(write.word);
        }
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
        self.rest.written(block, write);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.rest.read(block, read);
        if read.region == self.region
            && let Bank::Stands { raised, enabled } = self.bank.get()
        {
            if read.offset == offset!(raw::OFFSET) {
                block.set(read.offset, raised);
            } else if read.offset == offset!(status::OFFSET) {
                block.set(read.offset, raised & enabled);
            } else {
                // Its other words are not the bank's.
            }
        }
    }
}
