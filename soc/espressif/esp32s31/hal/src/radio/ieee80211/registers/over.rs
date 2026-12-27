//! The Wi-Fi owners over a journal of register accesses, for the tests of single operations: every
//! part has the words of its instance, as on the chip, and what a run left is told by instance.

use std::{collections::BTreeSet, vec::Vec};

use oer_portable_machine_model::{AsWritten, JournalLog, Region, Unmarked, Width};
use oer_portable_values_address_space::Offset;

use super::RadioAccess;
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};

type Log = JournalLog<AsWritten, Unmarked>;

/// The registers of a run, and what they held before it.
pub(crate) struct Registers {
    log: Log,
    memories: RadioMemories,
    before: Vec<(Region, Vec<u32>)>,
}

impl Registers {
    /// Every word `fill`.
    pub(crate) fn filled(fill: u32) -> Self {
        let mut log = Log::new(AsWritten);
        let memories = RadioMemories::new(&mut log, fill);
        let before = log.memories();
        Self {
            log,
            memories,
            before,
        }
    }

    /// The same, with `value` in the word of `MODEM_PWR` at `offset`.
    pub(crate) fn with_power(self, offset: Offset, value: u32) -> Self {
        let memory = self.memories.modem_pwr;
        self.log.write_at(memory, offset, Width::Word, value);
        let before = self.log.memories();
        Self { before, ..self }
    }

    /// The owners.
    pub(crate) fn owners(&self) -> RadioAccess<JournalPlacement<'_, AsWritten, Unmarked>> {
        RadioAccess::hooked(&self.log, self.memories).expect("each memory holds its block's window")
    }

    /// Every changed word as its instance, its offset and what it holds now, in the order of the
    /// instances and of the memory.
    pub(crate) fn changes(&self) -> Vec<(&'static str, usize, u32)> {
        let mut changes = Vec::new();
        for ((region, before), (_, after)) in self.before.iter().zip(self.log.memories()) {
            let words = (0..).step_by(4).zip(before.iter().zip(after));
            let changed = words.filter(|(_, (before, after))| *before != after);
            changes.extend(changed.map(|(offset, (_, after))| (region.name(), offset, after)));
        }
        changes
    }

    /// Which words changed, in no order: where each lies in its instance is the model's to say.
    pub(crate) fn changed(&self) -> BTreeSet<(&'static str, usize)> {
        let changes = self.changes().into_iter();
        changes
            .map(|(instance, offset, _)| (instance, offset))
            .collect()
    }
}
