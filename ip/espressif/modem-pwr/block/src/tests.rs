//! The memory of the block's operations' tests: its two owners over a journal of register accesses,
//! and what a run left in the words. The tests of the mixed mode word stand here.

use std::{collections::BTreeSet, vec, vec::Vec};

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Direction, JournalLog, OneBlock, Unmarked};
use oer_portable_values_address_space::Offset;

use crate::registers::{
    InterruptEnable, InterruptEvents, LowPowerTimer, WifiWords, word_0058_opaque as mode,
};
use crate::{MacPowerInterruptRegisters, WifiPowerWords};

/// The words up to the block's last.
const WORDS: usize = 0x8d4 / 4;

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = WORDS * 4;
}

type Log = JournalLog<OneBlock, Unmarked>;
type Placed<'l> = Hooked<'l, Log, Unit>;

/// The block's two owners.
pub(crate) struct Owners<'l> {
    pub(crate) power: WifiPowerWords<Placed<'l>>,
    pub(crate) power_interrupts: MacPowerInterruptRegisters<Placed<'l>>,
}

/// The owners over `log`.
pub(crate) fn owners(log: &Log) -> Owners<'_> {
    Owners {
        power: WifiPowerWords::new(WifiWords::new(Block::hooked_at(log, Unit))),
        power_interrupts: MacPowerInterruptRegisters::new(
            InterruptEnable::new(Block::hooked_at(log, Unit)),
            InterruptEvents::new(Block::hooked_at(log, Unit)),
        ),
    }
}

/// The words of a run, and what they held before it.
pub(crate) struct Registers {
    log: Log,
    before: Vec<u32>,
}

impl Registers {
    /// Every word `fill`.
    pub(crate) fn filled(fill: u32) -> Self {
        let log = Log::new(OneBlock(&crate::facts::FACTS));
        log.fill(fill);
        Self {
            log,
            before: vec![fill; WORDS],
        }
    }

    /// The same, with `value` in the word at `offset`, whoever writes it.
    pub(crate) fn with_power(self, offset: Offset, value: u32) -> Self {
        self.log.lend(Unit, |block| block.set(offset, value));
        let before = self.words();
        Self { before, ..self }
    }

    pub(crate) fn owners(&self) -> Owners<'_> {
        owners(&self.log)
    }

    fn words(&self) -> Vec<u32> {
        let block = self.owners();
        let words = self.log.memories().pop().expect("the one memory").1;
        drop(block);
        words
    }

    /// Every changed word as its offset and what it holds now, in the order of the memory.
    pub(crate) fn changes(&self) -> Vec<(usize, u32)> {
        let words = (0..).step_by(4).zip(self.before.iter().zip(self.words()));
        words
            .filter(|(_, (before, after))| *before != after)
            .map(|(offset, (_, after))| (offset, after))
            .collect()
    }

    /// What was stored into the word at `offset`, which may hold nothing of it.
    pub(crate) fn stored(&self, offset: Offset) -> Vec<u32> {
        let stores = self.log.accesses().into_iter();
        stores
            .filter(|access| access.direction == Direction::Write && access.offset == offset)
            .map(|access| access.value)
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
