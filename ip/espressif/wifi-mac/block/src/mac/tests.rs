//! Two runs of the MAC's operations over one journal's form: an operation
//! against the generated accessors with literal values.

use oer_portable_machine_mmio::hook::Hooked;
use oer_portable_machine_model::{Direction, JournalLog, Read, Unmarked, compare_runs};

use super::Mac;
use crate::registers;

/// What a word answers a read with.
type Answer = fn(&Read) -> u32;
type Log = JournalLog<Answer, Unmarked>;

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
    read.written()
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
            || answer,
            |log| over(log, fill, &operation),
            |log| over(log, fill, &expected),
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

/// The words `operation` stores over words of `fill`, in their order: for a
/// store of a whole word, which no field accessor makes.
pub(super) fn stored(fill: u32, operation: impl FnOnce(&mut Registers<'_>)) -> std::vec::Vec<u32> {
    let mut log = JournalLog::new(as_written as Answer);
    over(&mut log, fill, operation);
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| access.value)
        .collect()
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
    let mut log = JournalLog::new(answer);
    let mut value = None;
    over(&mut log, fill, |mac| value = Some(operation(mac)));
    value.expect("the operation ran")
}
