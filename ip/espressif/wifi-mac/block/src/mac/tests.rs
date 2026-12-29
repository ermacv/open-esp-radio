//! Two runs of the MAC's operations over one journal's form: an operation
//! against the generated accessors with literal values.

use oer_portable_machine_mmio::hook::Hooked;
use std::boxed::Box;

use oer_portable_machine_model::{
    Answers, BlockFacts, BlockWords, Direction, Entry, EntryIndex, JournalLog, Probe, Read, Region,
    Unmarked, Write, compare_runs, compare_runs_by,
};

use super::Mac;
use crate::registers;

/// What a word answers a read with.
type Answer = fn(&Read) -> u32;
type Log = JournalLog<Answered, Unmarked>;

/// The words of the block, each read answered by a test's own rule: a difference names its registers by the facts.
pub(super) struct Answered(Answer);

impl Answers for Answered {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        block.set(read.offset, (self.0)(read));
    }

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}

    fn facts(&self, _: Region) -> Option<&'static BlockFacts> {
        Some(&oer_ip_espressif_testing_words::WIFI_MAC)
    }
}

/// The MAC over a test's journal.
pub(super) type Registers<'l> = Mac<Hooked<'l, Log, Unit>>;

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = registers::SIZE;
}

/// `run` over a journal whose every word is `fill`.
fn over(log: &mut Log, fill: u32, run: impl FnOnce(&mut Registers<'_>)) {
    log.fill(fill);
    run(&mut Mac::hooked(log));
}

/// A word answers what was written.
fn as_written(read: &Read) -> u32 {
    read.word
}

/// `operation` makes the accesses `expected` makes, fences among them, in its
/// order: over words of zeros and over words of ones.
pub(super) fn same(operation: impl Fn(&mut Registers<'_>), expected: impl Fn(&mut Registers<'_>)) {
    same_answered(as_written, operation, expected);
}

/// As [`same`], each read answered by `answer`.
pub(super) fn same_answered(
    answer: Answer,
    operation: impl Fn(&mut Registers<'_>),
    expected: impl Fn(&mut Registers<'_>),
) {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || Answered(answer),
            |log| over(log, fill, &operation),
            |log| over(log, fill, &expected),
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

/// The MAC over what names a register to the journal.
pub(super) type Named<'p> = Mac<Hooked<'p, Probe, Unit>>;

/// A vendor's word: its register, by the read of it, and the word, whole.
pub(super) type Whole = (Box<dyn Fn(&Named<'_>)>, u32);

/// The [`Whole`] of the register that a read of `Mac::words` reads.
macro_rules! whole {
    ($read:ident($($index:expr)?), $word:expr) => {{
        let named: Box<dyn Fn(&crate::mac::tests::Named<'_>)> = Box::new(move |mac| {
            mac.words.$read($($index)?);
        });
        (named, $word)
    }};
}
pub(super) use whole;

/// `operation` over words of `fill` stores the words of `vendor`, each whole in its register, in this order and
/// no other.
pub(super) fn stores(
    fill: u32,
    operation: impl FnOnce(&mut Registers<'_>),
    vendor: impl IntoIterator<Item = Whole>,
) {
    let stores = |entries: &[Entry<Unmarked>]| {
        let entries = entries.iter().enumerate();
        entries
            .filter(|(_, entry)| {
                matches!(entry, Entry::Access(access) if access.direction == Direction::Write)
            })
            .map(|(at, entry)| (EntryIndex::new(at), *entry))
            .collect()
    };
    let parted = compare_runs_by(
        || Answered(as_written),
        stores,
        |log| over(log, fill, operation),
        |log| {
            for (named, word) in vendor {
                log.store_whole(|at| named(&Mac::hooked(at)), word);
            }
        },
    );
    assert_eq!(parted, None, "over {fill:#x}");
}

/// `operation`'s own value over words of `fill`: for a reading.
pub(super) fn read<R>(fill: u32, operation: impl FnOnce(&mut Registers<'_>) -> R) -> R {
    read_over(as_written, fill, operation)
}

/// As [`read`], each read answered by `answer`.
pub(super) fn read_answered<R>(
    answer: Answer,
    operation: impl FnOnce(&mut Registers<'_>) -> R,
) -> R {
    read_over(answer, 0, operation)
}

fn read_over<R>(answer: Answer, fill: u32, operation: impl FnOnce(&mut Registers<'_>) -> R) -> R {
    let mut log = JournalLog::new(Answered(answer));
    let mut value = None;
    over(&mut log, fill, |mac| value = Some(operation(mac)));
    value.expect("the operation ran")
}
