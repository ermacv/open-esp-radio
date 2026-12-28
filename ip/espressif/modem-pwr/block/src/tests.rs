//! The memory of the block's operations' tests: its two owners over a journal of register accesses,
//! and what a run left in the words. The tests of the mixed mode word stand here.

use std::{collections::BTreeSet, vec, vec::Vec};

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{AsWritten, JournalBlock, JournalLog, Region, Unmarked, Width};
use oer_portable_values_address_space::{Address, Offset};

use crate::registers::{
    InterruptEnable, InterruptEvents, LowPowerTimer, WifiWords, word_0058_opaque as mode,
};
use crate::{MacPowerInterruptRegisters, WifiPowerWords};

/// The words up to the block's last.
const WORDS: usize = 0x8d4 / 4;

pub(crate) const REGION: Region = match Region::new("modem_pwr", Address::new(0x1000), WORDS * 4) {
    Some(region) => region,
    None => panic!("the block's words are a region"),
};

type Log = JournalLog<AsWritten, Unmarked>;
type Placed<'l> = Hooked<'l, Log>;

/// The block's two owners.
pub(crate) struct Owners<'l> {
    pub(crate) power: WifiPowerWords<Placed<'l>>,
    pub(crate) power_interrupts: MacPowerInterruptRegisters<Placed<'l>>,
}

/// The owners over `memory` of `log`.
pub(crate) fn owners(log: &Log, memory: JournalBlock) -> Owners<'_> {
    const HOLDS: &str = "the memory holds the block";
    Owners {
        power: WifiPowerWords::new(WifiWords::new(Block::hooked(log, memory).expect(HOLDS))),
        power_interrupts: MacPowerInterruptRegisters::new(
            InterruptEnable::new(Block::hooked(log, memory).expect(HOLDS)),
            InterruptEvents::new(Block::hooked(log, memory).expect(HOLDS)),
        ),
    }
}

/// The words of a run, and what they held before it.
pub(crate) struct Registers {
    log: Log,
    memory: JournalBlock,
    before: Vec<u32>,
}

impl Registers {
    /// Every word `fill`.
    pub(crate) fn filled(fill: u32) -> Self {
        let mut log = Log::new(AsWritten);
        let memory = log.block(REGION, fill);
        Self {
            log,
            memory,
            before: vec![fill; WORDS],
        }
    }

    /// The same, with `value` in the word at `offset`.
    pub(crate) fn with_power(self, offset: Offset, value: u32) -> Self {
        self.log.write_at(self.memory, offset, Width::Word, value);
        let before = self.words();
        Self { before, ..self }
    }

    pub(crate) fn owners(&self) -> Owners<'_> {
        owners(&self.log, self.memory)
    }

    fn words(&self) -> Vec<u32> {
        let mut memories = self.log.memories();
        memories.pop().expect("the one memory").1
    }

    /// Every changed word as its offset and what it holds now, in the order of the memory.
    pub(crate) fn changes(&self) -> Vec<(usize, u32)> {
        let words = (0..).step_by(4).zip(self.before.iter().zip(self.words()));
        words
            .filter(|(_, (before, after))| *before != after)
            .map(|(offset, (_, after))| (offset, after))
            .collect()
    }

    /// Which words changed.
    pub(crate) fn changed(&self) -> BTreeSet<usize> {
        self.changes()
            .into_iter()
            .map(|(offset, _)| offset)
            .collect()
    }
}

#[test]
fn mode_trigger_preserves_every_other_bit_of_the_fresh_read() {
    let mut memory = vec![0; WORDS];
    let slot = mode::OFFSET / size_of::<u32>();
    // Include an asserted read-only CONTROL_2, as observed on silicon, and
    // opaque lanes. Start with the trigger lane clear; preserve all others.
    let inherited = (0xa5a5_5a5a | mode::CONTROL_2_MASK) & !mode::CONTROL_1_MASK;
    memory[slot] = inherited;
    {
        let mut owner = LowPowerTimer::host(&mut memory).expect("owned host aperture");
        assert!(owner.read_word_0058_opaque().control_2());
        owner.trigger_word_0058_opaque_control_1();
    }
    assert_eq!(memory[slot], inherited | mode::CONTROL_1_MASK);
}

#[test]
fn ordinary_mode_update_never_replays_a_read_trigger_lane() {
    let mut memory = vec![0; WORDS];
    let slot = mode::OFFSET / size_of::<u32>();
    // A plain-RW regression would replay this one while changing control0/4.
    let inherited = 0xa5a5_5a5a | mode::CONTROL_1_MASK;
    memory[slot] = inherited;
    {
        let mut owner = LowPowerTimer::host(&mut memory).expect("owned host aperture");
        owner.modify_word_0058_opaque(|w| {
            w.clear_control_0().set_control_4();
        });
    }
    let expected =
        (inherited & !(mode::CONTROL_0_MASK | mode::CONTROL_1_MASK)) | mode::CONTROL_4_MASK;
    assert_eq!(memory[slot], expected);
}
