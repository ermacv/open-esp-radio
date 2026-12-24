//! Two runs of the MAC's operations over one journal's form: an operation
//! against the generated accessors with literal values.

use oer_portable_machine_mmio::hook::Hooked;
use oer_portable_machine_model::{
    AsWritten, Direction, JournalLog, Region, Unmarked, compare_runs,
};
use oer_portable_values_address_space::Address;

use super::Mac;
use crate::registers;

type Log = JournalLog<AsWritten, Unmarked>;

/// The MAC over a test's journal.
pub(super) type Registers<'l> = Mac<Hooked<'l, Log>>;

fn region() -> Region {
    Region::new("WIFI_MAC", Address::new(0x1000), registers::SIZE).expect("the block's region")
}

/// `run` over a journal whose every word is `fill`.
fn over(log: &mut Log, fill: u32, run: impl FnOnce(&mut Registers<'_>)) {
    let memory = log.block(region(), fill);
    run(&mut Mac::hooked(log, memory));
}

/// `operation` makes the accesses `expected` makes, fences among them, in its
/// order: over words of zeros and over words of ones.
pub(super) fn same(operation: impl Fn(&mut Registers<'_>), expected: impl Fn(&mut Registers<'_>)) {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || AsWritten,
            |log| over(log, fill, &operation),
            |log| over(log, fill, &expected),
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

/// The words `operation` stores over words of `fill`, in their order: for a
/// store of a whole word, which no field accessor makes.
pub(super) fn stored(fill: u32, operation: impl FnOnce(&mut Registers<'_>)) -> std::vec::Vec<u32> {
    let mut log = JournalLog::new(AsWritten);
    over(&mut log, fill, operation);
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| access.value)
        .collect()
}
