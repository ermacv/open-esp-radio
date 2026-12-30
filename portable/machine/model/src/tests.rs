use alloc::vec::Vec;
use core::cell::RefCell;

use oer_portable_machine_mmio::{Block, Fence, Registers, hook::Hooked, sharing::Owned};

use super::*;

struct Pair;

impl Registers for Pair {
    type Sharing = Owned;
    const WORDS: &'static [usize] = &[0, 4];
    const BYTES: &'static [usize] = &[9];
}

/// The region of `bytes` bytes from `base`, named `name`: the tests'
/// regions all end inside the 32-bit space.
const fn region(name: &'static str, base: u32, bytes: u32) -> Region {
    match Region::new(
        name,
        Address::new(base),
        oer_portable_values_address_space::Offset::new(bytes),
    ) {
        Some(region) => region,
        None => panic!("a test's region ends inside the 32-bit space"),
    }
}

/// `bytes` bytes from a block's base.
const fn at(bytes: u32) -> Offset {
    Offset::new(bytes)
}

/// The run's time at `micros` microseconds.
const fn us(micros: u64) -> RunInstant {
    RunInstant::from_micros(micros)
}

/// The tests' instance: 16 bytes.
struct Unit;
impl Instance for Unit {
    const BASE: usize = 0x6000_1000;
    const BYTES: usize = 16;
}
const REGION: Region = Region::of::<Unit>();

/// A block of the tests over the unit's memory of `log`.
fn placed<A: Answers, M: Copy>(
    log: &JournalLog<A, M>,
) -> Block<Hooked<'_, JournalLog<A, M>, Unit>, Pair> {
    Block::hooked(log)
}

/// A journal whose memories hold `fill` in every word.
fn log<A: Answers>(answers: A, fill: u32) -> JournalLog<A> {
    let log = JournalLog::new(answers);
    log.fill(fill);
    log
}

#[test]
fn every_access_is_recorded_in_order_with_its_value() {
    let log = log(AsWritten, 0x55);
    let mut block = placed(&log);
    block.write::<4>(0x1234_5678);
    let read = block.read::<4>();
    block.write_byte::<9>(0x1ab);
    let byte = block.read_byte::<9>();
    let first = block.read::<0>();
    assert_eq!((read, byte, first), (0x1234_5678, 0xab, 0x55));
    let access = |offset, width, direction, value| Access {
        region: REGION,
        offset: at(offset),
        width,
        direction,
        value,
    };
    assert_eq!(
        log.accesses(),
        [
            access(4, Width::Word, Direction::Write, 0x1234_5678),
            access(4, Width::Word, Direction::Read, 0x1234_5678),
            access(9, Width::Byte, Direction::Write, 0xab),
            access(9, Width::Byte, Direction::Read, 0xab),
            access(0, Width::Word, Direction::Read, 0x55),
        ]
    );
    // The byte's write kept the other bytes of its word.
    assert_eq!(log.word(REGION, at(8)), Some(0x0000_ab55));
}

#[test]
fn a_read_finds_what_the_test_s_function_makes_of_its_word() {
    // Word 4 counts its reads on what was written there; word 0 stands as written.
    let answers = |read: &Read| match read.offset.get() {
        4 => read.word.wrapping_add(1),
        _ => read.word,
    };
    let log = log(answers, 0);
    let mut block = placed(&log);
    assert_eq!((block.read::<4>(), block.read::<4>()), (1, 2));
    assert_eq!(log.word(REGION, at(4)), Some(2), "the memory holds it");
    block.write::<4>(41);
    block.write::<0>(7);
    assert_eq!((block.read::<4>(), block.read::<0>()), (42, 7));
    // A byte's read is its byte of the word as written.
    block.write_byte::<9>(0xab);
    assert_eq!(block.read_byte::<9>(), 0xab);
}

#[test]
fn blocks_over_one_memory_see_each_others_writes() {
    let log = log(AsWritten, 0);
    let mut first = placed(&log);
    let second = placed(&log);
    first.write::<0>(7);
    assert_eq!(second.read::<0>(), 7);
    assert_eq!(log.accesses().len(), 2);
}

/// One memory an instance: every block of it stands over that one, and another over its own.
#[test]
fn an_instance_has_one_memory_and_no_other_s() {
    struct Beside;
    impl Instance for Beside {
        const BASE: usize = 0x6000_2000;
        const BYTES: usize = 12;
    }
    let log = log(AsWritten, 3);
    let mut unit = placed(&log);
    let mut beside = Block::<Hooked<'_, _, Beside>, Pair>::hooked(&log);
    unit.write::<0>(1);
    beside.write::<0>(2);
    assert_eq!((placed(&log).read::<0>(), beside.read::<0>()), (1, 2));
    assert_eq!(log.memories().len(), 2);
    assert_eq!(
        (REGION.name(), Region::of::<Beside>().name()),
        ("Unit", "Beside")
    );
}

/// Two instances over one address are a fault of their test: the second has no memory, and no comparison of its
/// accesses holds.
#[test]
fn an_instance_over_another_s_addresses_has_no_memory_and_compares_to_nothing() {
    struct Over;
    impl Instance for Over {
        const BASE: usize = Unit::BASE + 12;
        const BYTES: usize = 16;
    }
    let run = |log: &mut JournalLog<AsWritten>| {
        placed(log).write::<0>(1);
        Block::<Hooked<'_, _, Over>, Pair>::hooked(log).write::<0>(1);
    };
    let difference = compare_runs(|| AsWritten, run, run).expect("no memory is no agreement");
    assert_eq!(difference.index, EntryIndex::new(1));
    let log = log(AsWritten, 0);
    let _unit = placed(&log);
    assert_eq!(log.block(Region::of::<Over>(), 0), None);
    assert_eq!(log.block(REGION, 0), None);
}

#[test]
fn the_first_difference_names_the_first_access_where_two_runs_part() {
    let run = |value: u32| {
        let log = log(AsWritten, 0);
        let mut block = placed(&log);
        block.write::<0>(1);
        block.write::<4>(value);
        block.write::<0>(2);
        log.entries()
    };
    let write = |offset, value| Access {
        region: REGION,
        offset: at(offset),
        width: Width::Word,
        direction: Direction::Write,
        value,
    };
    let (same, other) = (run(3), run(4));
    assert_eq!(first_difference(&same, &run(3)), None);
    let difference = first_difference(&same, &other).unwrap();
    assert_eq!(difference.index, EntryIndex::new(1));
    assert_eq!(difference.first, Some(Entry::Access(write(4, 3))));
    assert_eq!(difference.second, Some(Entry::Access(write(4, 4))));
    let shorter = &same[..2];
    assert_eq!(
        first_difference(&same, shorter),
        Some(Difference {
            index: EntryIndex::new(2),
            first: same.get(2).copied(),
            second: None,
            registers: [None; 2],
            label: None,
        })
    );
}

#[test]
fn two_runs_over_the_same_answers_are_compared_by_their_journals() {
    let writes = |values: [u32; 2]| {
        move |log: &mut JournalLog<AsWritten>| {
            let mut block = placed(log);
            block.write::<0>(values[0]);
            let _ = block.read::<4>();
            block.write::<0>(values[1]);
        }
    };
    assert_eq!(
        compare_runs(|| AsWritten, writes([1, 2]), writes([1, 2])),
        None
    );
    let difference = compare_runs(|| AsWritten, writes([1, 2]), writes([1, 3])).unwrap();
    assert_eq!(difference.index, EntryIndex::new(2));
    let access = |value| {
        Some(Entry::Access(Access {
            region: REGION,
            offset: at(0),
            width: Width::Word,
            direction: Direction::Write,
            value,
        }))
    };
    assert_eq!(
        (difference.first, difference.second, difference.label),
        (access(2), access(3), None)
    );
}

/// A device that counts the writes of word 0 and answers word 4 with the
/// count, as a model keeps its device's state.
#[derive(Default)]
struct Counter {
    writes: Cell<u32>,
    last_word: Cell<u32>,
}

impl Answers for Counter {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.offset == at(4) {
            block.set(at(4), self.writes.get());
        }
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if write.offset.get() / 4 == 0 {
            self.writes.set(self.writes.get().saturating_add(1));
            self.last_word.set(block.word(write.offset));
        }
    }
}

/// A device whose word at offset 4 holds nothing written: it reads zero.
struct TriggerAtFour;

impl Answers for TriggerAtFour {
    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        if write.offset.get() / 4 == 1 {
            block.set(write.offset, 0);
        }
    }
}

#[test]
fn a_word_keeps_what_its_model_says_it_holds_after_a_write() {
    let log = log(TriggerAtFour, 0x55);
    let mut block = placed(&log);
    block.write::<4>(0x1000_0000);
    block.write::<0>(0x1234_5678);
    let (trigger, plain) = (block.read::<4>(), block.read::<0>());
    assert_eq!((trigger, plain), (0, 0x1234_5678));
    assert_eq!(log.word(REGION, at(4)), Some(0));
    assert_eq!(log.word(REGION, at(0)), Some(0x1234_5678));
    // The record keeps the value written, not the word kept.
    assert!(log.accesses().contains(&Access {
        region: REGION,
        offset: at(4),
        width: Width::Word,
        direction: Direction::Write,
        value: 0x1000_0000,
    }));
}

#[test]
fn a_model_is_told_of_each_write_after_the_memory_holds_it() {
    let log = log(Counter::default(), 0x55);
    let mut block = placed(&log);
    assert_eq!(block.read::<4>(), 0);
    block.write::<0>(7);
    block.write_byte::<9>(1);
    // A byte of another word is not word 0's.
    assert_eq!(block.read::<4>(), 1);
    assert_eq!(log.answers().last_word.get(), 7);
    block.write::<0>(9);
    assert_eq!(block.read::<4>(), 2);
}

#[test]
fn each_run_s_models_are_made_fresh() {
    let run = |log: &mut JournalLog<Counter>| {
        let mut block = placed(log);
        block.write::<0>(1);
        let _ = block.read::<4>();
    };
    // The second run's read finds one write, not two.
    assert_eq!(compare_runs(Counter::default, run, run), None);
}

/// A test's mark: a settle of these microseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Settle(u32);

#[test]
fn marks_take_their_place_among_the_accesses_and_part_in_equality() {
    let run = |settle: u32, after_write: bool| {
        move |log: &mut JournalLog<AsWritten, Settle>| {
            let mut block = placed(log);
            log.mark(Settle(1));
            block.write::<0>(1);
            if !after_write {
                log.mark(Settle(settle));
            }
            let _ = block.read::<4>();
            if after_write {
                log.mark(Settle(settle));
            }
        }
    };
    let mut log = JournalLog::<_, Settle>::marked(AsWritten);
    run(2, false)(&mut log);
    let write = Access {
        region: REGION,
        offset: at(0),
        width: Width::Word,
        direction: Direction::Write,
        value: 1,
    };
    let read = Access {
        offset: at(4),
        direction: Direction::Read,
        value: 0,
        ..write
    };
    assert_eq!(
        log.entries(),
        [
            Entry::Mark(Settle(1)),
            Entry::Access(write),
            Entry::Mark(Settle(2)),
            Entry::Access(read),
        ]
    );
    assert_eq!(log.accesses(), [write, read]);
    assert_eq!(
        compare_runs(|| AsWritten, run(2, false), run(2, false)),
        None
    );
    let other_micros = compare_runs(|| AsWritten, run(2, false), run(3, false)).unwrap();
    assert_eq!(
        (other_micros.index, other_micros.first, other_micros.second),
        (
            EntryIndex::new(2),
            Some(Entry::Mark(Settle(2))),
            Some(Entry::Mark(Settle(3)))
        )
    );
    let other_place = compare_runs(|| AsWritten, run(2, false), run(2, true)).unwrap();
    assert_eq!(
        (other_place.index, other_place.first, other_place.second),
        (
            EntryIndex::new(2),
            Some(Entry::Mark(Settle(2))),
            Some(Entry::Access(read))
        )
    );
    // A mark after the last access ends the record.
    let mut after = JournalLog::<_, Settle>::marked(AsWritten);
    run(2, true)(&mut after);
    assert_eq!(after.entries().last(), Some(&Entry::Mark(Settle(2))));
}

#[test]
fn a_difference_names_the_step_it_lies_in_and_labels_are_not_entries() {
    let procedure = |log: &mut JournalLog<AsWritten>| {
        let mut block = placed(log);
        block.write::<0>(1);
        block.write::<4>(2);
        block.write::<0>(4);
    };
    let expectation = |last: u32| {
        move |log: &mut JournalLog<AsWritten>| {
            let mut block = placed(log);
            log.label("start");
            block.write::<0>(1);
            log.label("parameter and end");
            block.write::<4>(2);
            block.write::<0>(last);
        }
    };
    assert_eq!(compare_runs(|| AsWritten, procedure, expectation(4)), None);
    let difference = compare_runs(|| AsWritten, procedure, expectation(5)).unwrap();
    assert_eq!(
        (difference.index, difference.label),
        (EntryIndex::new(2), Some("parameter and end"))
    );
    // The first run's label where the second has none.
    let difference = compare_runs(|| AsWritten, expectation(5), procedure).unwrap();
    assert_eq!(difference.label, Some("parameter and end"));
    let before = compare_runs(
        || AsWritten,
        |log: &mut JournalLog<AsWritten>| {
            let mut block = placed(log);
            block.write::<0>(9);
        },
        expectation(4),
    )
    .unwrap();
    assert_eq!(
        (before.index, before.label),
        (EntryIndex::new(0), Some("start"))
    );
}

#[test]
fn a_journal_gives_the_memory_and_offset_that_hold_an_address() {
    let log = JournalLog::new(AsWritten);
    let low = log.block(region("low", 0x6000_0000, 0x10), 0).unwrap();
    let high = log.block(region("high", 0x6000_0100, 8), 0).unwrap();
    assert_eq!(log.block_at(Address::new(0x6000_0000)), Some((low, at(0))));
    assert_eq!(
        log.block_at(Address::new(0x6000_000f)),
        Some((low, at(0xf)))
    );
    assert_eq!(log.block_at(Address::new(0x6000_0010)), None);
    // Each memory's first and last byte; the byte past each; below both.
    assert_eq!(log.block_at(Address::new(0x6000_0100)), Some((high, at(0))));
    assert_eq!(log.block_at(Address::new(0x6000_0104)), Some((high, at(4))));
    assert_eq!(log.block_at(Address::new(0x6000_0107)), Some((high, at(7))));
    assert_eq!(log.block_at(Address::new(0x6000_0108)), None);
    assert_eq!(log.block_at(Address::new(0x5fff_ffff)), None);
    // A journal with no memory placed gives none.
    assert_eq!(
        JournalLog::new(AsWritten).block_at(Address::new(0x6000_0000)),
        None
    );
    // An access by the memory found reaches the word at that offset.
    log.store(high, 4, 7);
    assert_eq!(log.word(region("high", 0x6000_0100, 8), at(4)), Some(7));
}

/// A region is its addresses: its name tells no two apart.
#[test]
fn two_regions_of_the_same_addresses_are_one() {
    let one = region("one", 0x6000_0000, 8);
    let other = region("other", 0x6000_0000, 8);
    assert_eq!(one, other);
    assert_ne!(one, region("one", 0x6000_0000, 12));
    let log = JournalLog::new(AsWritten);
    assert!(log.block(one, 7).is_some());
    assert_eq!(log.word(other, at(0)), Some(7));
    assert_eq!(
        (one.name(), one.base(), one.bytes()),
        ("one", Address::new(0x6000_0000), at(8))
    );
}

/// The view of the tests: each write's value, its source entry's index.
fn writes_only(entries: &[Entry<Settle>]) -> Vec<(EntryIndex, Entry<u32>)> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| match entry {
            Entry::Access(access) if access.direction == Direction::Write => {
                Some((EntryIndex::new(at), Entry::Mark(access.value)))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn two_runs_compared_by_a_view_part_where_the_views_part_with_its_step() {
    let run = |last: u32, read: bool| {
        move |log: &mut JournalLog<AsWritten, Settle>| {
            let mut block = placed(log);
            log.label("first");
            block.write::<0>(1);
            if read {
                let _ = block.read::<4>();
            }
            log.mark(Settle(1));
            log.label("second");
            block.write::<4>(2);
            log.label("third");
            block.write::<0>(last);
        }
    };
    // A read and a mark the view drops make no difference.
    assert_eq!(
        compare_runs_by(|| AsWritten, writes_only, run(3, true), run(3, false)),
        None
    );
    // The third write differs: the view's index 2, in the third step,
    // though the records part at another index.
    assert_eq!(
        compare_runs_by(|| AsWritten, writes_only, run(3, true), run(4, false)),
        Some(Difference {
            index: EntryIndex::new(2),
            first: Some(Entry::Mark(3)),
            second: Some(Entry::Mark(4)),
            registers: [None; 2],
            label: Some("third"),
        })
    );
    // One view ends early: the step is the longer run's.
    let shorter = |log: &mut JournalLog<AsWritten, Settle>| {
        let mut block = placed(log);
        log.label("only");
        block.write::<0>(1);
    };
    assert_eq!(
        compare_runs_by(|| AsWritten, writes_only, run(3, false), shorter),
        Some(Difference {
            index: EntryIndex::new(1),
            first: Some(Entry::Mark(2)),
            second: None,
            registers: [None; 2],
            label: Some("second"),
        })
    );
}

#[test]
fn a_byte_write_keeps_every_other_byte_of_its_word() {
    let log = log(AsWritten, 0x5555_5555);
    let mut block = placed(&log);
    block.write_byte::<9>(0xab);
    assert_eq!(log.word(REGION, at(8)), Some(0x5555_ab55));
}

/// What a model saw of the run's time: each write's and each read's.
#[derive(Default)]
struct Clocked {
    writes: RefCell<Vec<(Offset, RunInstant)>>,
    reads: RefCell<Vec<(Offset, RunInstant)>>,
}

impl Answers for Clocked {
    fn read(&self, _: &mut BlockWords<'_>, read: &Read) {
        self.reads.borrow_mut().push((read.offset, read.now));
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        self.writes.borrow_mut().push((write.offset, write.now));
    }
}

#[test]
fn a_run_s_time_starts_at_zero_and_moves_only_when_moved() {
    let log = log(AsWritten, 0);
    assert_eq!(log.time().now(), RunInstant::from_micros(0));
    let mut block = placed(&log);
    block.write::<0>(1);
    block.read::<0>();
    assert_eq!(log.time().now(), RunInstant::from_micros(0));
    log.time().advance(RunDuration::from_micros(10));
    assert_eq!(log.time().now(), RunInstant::from_micros(10));
}

#[test]
fn each_access_carries_the_run_s_time() {
    let log = log(Clocked::default(), 0);
    let mut block = placed(&log);
    block.read::<4>();
    log.time().advance(RunDuration::from_micros(3));
    block.write::<0>(1);
    log.time().advance(RunDuration::from_micros(4));
    block.read::<4>();
    block.read::<0>();
    log.time().advance(RunDuration::from_micros(2));
    block.write_byte::<9>(5);
    block.read_byte::<9>();
    // No access moves the run's time.
    block.write::<0>(2);
    block.read::<4>();
    log.time().advance(RunDuration::from_micros(1));
    block.write::<4>(6);
    block.read::<0>();
    assert_eq!(
        *log.answers().writes.borrow(),
        [
            (at(0), us(3)),
            (at(9), us(9)),
            (at(0), us(9)),
            (at(4), us(10))
        ]
    );
    assert_eq!(
        *log.answers().reads.borrow(),
        [
            (at(4), us(0)),
            (at(4), us(7)),
            (at(0), us(7)),
            (at(9), us(9)),
            (at(4), us(9)),
            (at(0), us(10))
        ]
    );
    assert_eq!(log.time().now(), RunInstant::from_micros(10));
}

/// A run goes on past the 32 bits of its counter: its clock does not begin anew, and a settle over the counter's wrap
/// is as long as any other.
#[test]
fn a_run_goes_on_past_the_wrap_of_its_counter() {
    let log = log(AsWritten, 0);
    let wrap = RunDuration::from_micros(1 << 32);
    log.held(wrap);
    log.held(RunDuration::from_micros(7));
    let now = RunInstant::from_micros((1 << 32) + 7);
    assert_eq!(log.time().now(), now);
    let reading = Clock::<oer_portable_time_values::Monotonic>::now(&log.read_time());
    assert_eq!(reading.as_micros(), now.as_micros());
    let log = self::log(AsWritten, 0);
    log.time().advance(RunDuration::from_micros((1 << 32) - 3));
    let begun = log.time().now();
    let limit = SettleLimit::new(oer_portable_time_values::Duration::from_micros(10)).unwrap();
    oer_portable_time_contracts_settle::hold(oer_portable_time_contracts_settle::Settle::new(
        limit, &log,
    ));
    let took = log.time().now().saturating_duration_since(begun);
    assert!((10..=12).contains(&took.as_micros()), "{took:?}");
}

#[test]
fn each_run_compared_has_a_time_of_its_own() {
    let seen = RefCell::new(Vec::new());
    let difference = compare_runs(
        AsWritten::default,
        |log: &mut JournalLog<AsWritten>| {
            log.time().advance(RunDuration::from_micros(5));
            seen.borrow_mut().push(log.time().now());
            placed(log).write::<0>(1);
        },
        |log| {
            seen.borrow_mut().push(log.time().now());
            placed(log).write::<0>(1);
        },
    );
    assert_eq!(difference, None);
    assert_eq!(*seen.borrow(), [5, 0].map(RunInstant::from_micros));
}

#[test]
fn the_memories_are_given_as_the_run_left_them() {
    let log = log(AsWritten, 0x55);
    let mut block = placed(&log);
    assert!(log.block(region("other", 0x6000_2000, 8), 0).is_some());
    block.write::<4>(0x1234_5678);
    assert_eq!(
        log.memories(),
        [
            (REGION, alloc::vec![0x55, 0x1234_5678, 0x55, 0x55]),
            (region("other", 0x6000_2000, 8), alloc::vec![0, 0]),
        ]
    );
}

#[test]
fn a_sample_is_answered_by_the_models_and_not_recorded() {
    /// Answers each read with the run's time.
    struct Clocked;
    impl Answers for Clocked {
        fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
            block.set(
                read.offset,
                u32::try_from(read.now.as_micros()).unwrap() + 0x10,
            );
        }
        fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
    }
    let log = log(Clocked, 0x10);
    log.time().advance(RunDuration::from_micros(3));
    assert_eq!(
        log.sample_at(log.memory::<Unit>(), at(4), Width::Word),
        0x13
    );
    assert_eq!(
        log.sample_at(log.memory::<Unit>(), at(4), Width::Byte),
        0x13
    );
    assert_eq!(log.entries(), []);
}

/// The keeper of the gate and of the two reset lines of [`Other`], which has a word that stands through them.
struct Keeper;
impl Instance for Keeper {
    const BASE: usize = 0x6000_3000;
    const BYTES: usize = 8;
}

/// The other block, which is gated and reset.
struct Other;
impl Instance for Other {
    const BASE: usize = 0x6000_2000;
    const BYTES: usize = 16;
}

const fn control(name: &'static str, offset: u32, mask: u32) -> Control {
    Control {
        name,
        base: Region::of::<Keeper>().base(),
        offset: at(offset),
        mask,
    }
}

const fn word(offset: u32, name: &'static str) -> WordFacts {
    WordFacts {
        offset: at(offset),
        name,
        hardware: 0,
        triggers: 0,
        reset: 0,
        known: 0,
        stands: false,
        opens: 0,
        erases: &[],
    }
}

const BESIDE: BlockFacts = BlockFacts {
    name: "OTHER",
    gates: &[
        Gate {
            keeper: crate::Keeper::Clock,
            control: control("KEEPER.CLOCKS.OTHER_EN", 0, 1),
            from: at(4),
        },
        Gate {
            keeper: crate::Keeper::Power,
            control: control("KEEPER.CLOCKS.OTHER_OFF", 0, 2),
            from: at(12),
        },
    ],
    lines: &[
        control("KEEPER.RESETS.OTHER_A", 4, 1),
        control("KEEPER.RESETS.OTHER_B", 4, 2),
    ],
    words: &[
        word(0, "FREE"),
        WordFacts {
            reset: 0x30,
            known: u32::MAX,
            ..word(4, "RESETS")
        },
        WordFacts {
            hardware: 1,
            ..word(8, "MIXED")
        },
        WordFacts {
            stands: true,
            ..word(12, "STANDS")
        },
    ],
};
static OTHER: BlockFacts = BESIDE;
static KEEPER: BlockFacts = BlockFacts {
    name: "KEEPER",
    gates: &[],
    lines: &[],
    words: &[
        WordFacts {
            opens: 1,
            ..word(0, "CLOCKS")
        },
        WordFacts {
            erases: &[Region::of::<Other>().base()],
            ..word(4, "RESETS")
        },
    ],
};

/// A chip of the two, whose model counts the resets that it is told of.
#[derive(Default)]
struct Chip {
    resets: Cell<usize>,
}

impl Answers for Chip {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        // The bit that only the hardware writes, once a reset was told.
        if read.region == Region::of::<Other>() && read.offset == at(8) && self.resets.get() == 0 {
            block.put(at(8), 1, 1);
        }
    }

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        if region.base() == Region::of::<Other>().base() {
            Some(&OTHER)
        } else {
            (region.base() == Region::of::<Keeper>().base()).then_some(&KEEPER)
        }
    }

    fn reset(&self, region: Region, block: &mut BlockWords<'_>) {
        assert_eq!(region, Region::of::<Other>());
        assert_eq!(block.word(at(4)), 0x30, "the words are at their reset");
        self.resets.set(self.resets.get() + 1);
    }
}

type OfChip = JournalLog<Chip>;

fn stores<I: Instance>(log: &OfChip, offset: u32, word: u32) {
    log.write_at(Hook::memory::<I>(log), at(offset), Width::Word, word);
}

fn loads<I: Instance>(log: &OfChip, offset: u32) -> u32 {
    log.read_at(Hook::memory::<I>(log), at(offset), Width::Word)
}

/// A chip runs until its test says otherwise: a block is reached whether its keeper has a memory or not, and the gate
/// reads open.
#[test]
fn a_block_of_a_running_chip_answers() {
    let log = OfChip::new(Chip::default());
    stores::<Other>(&log, 4, 1);
    assert_eq!(loads::<Keeper>(&log, 0), 1);
    assert_eq!(loads::<Other>(&log, 4), 1);
}

/// Behind the chip's reset the run opens what it reaches; what lies before the gate's registers it reaches at once.
#[test]
fn a_run_behind_the_chip_s_reset_opens_its_gates() {
    let log = OfChip::new(Chip::default());
    log.begins_at_the_reset();
    assert_eq!(loads::<Other>(&log, 0), 0);
    assert_eq!(loads::<Keeper>(&log, 0), 0);
    stores::<Keeper>(&log, 0, 1);
    assert_eq!(loads::<Other>(&log, 4), 0x30);
}

#[test]
#[should_panic(
    expected = "OTHER is reached at 0x4 with its clock shut: KEEPER.CLOCKS.OTHER_EN is 0 (in the step: a start)"
)]
fn a_store_behind_a_gate_that_nobody_opened_fails() {
    let log = OfChip::new(Chip::default());
    log.begins_at_the_reset();
    log.label("a start");
    stores::<Other>(&log, 4, 1);
}

#[test]
#[should_panic(expected = "OTHER is reached at 0x8 with its clock shut")]
fn a_load_behind_a_gate_that_the_run_shut_fails() {
    let log = OfChip::new(Chip::default());
    stores::<Keeper>(&log, 0, 0);
    loads::<Other>(&log, 8);
}

/// The power's switch is the other way round: a running chip has it at zero, and one is off. What lies before its
/// registers is reached.
#[test]
#[should_panic(
    expected = "OTHER is reached at 0xc with its power off: KEEPER.CLOCKS.OTHER_OFF is 1"
)]
fn a_load_of_a_memory_without_its_power_fails() {
    let log = OfChip::new(Chip::default());
    assert_eq!(loads::<Other>(&log, 12), 0);
    stores::<Keeper>(&log, 0, 3);
    assert_eq!(loads::<Other>(&log, 4), 0x30);
    loads::<Other>(&log, 12);
}

#[test]
#[should_panic(expected = "OTHER is reached at 0x0 in its reset: KEEPER.RESETS.OTHER_A is 1")]
fn an_access_of_a_block_held_in_its_reset_fails() {
    let log = OfChip::new(Chip::default());
    stores::<Keeper>(&log, 4, 3);
    loads::<Other>(&log, 0);
}

/// All its lines together erase a block, once as they rise: a word goes to its reset, one without a value to where it
/// began, one that stands stays. A line alone does nothing.
#[test]
fn the_lines_of_a_block_erase_it_together() {
    let log = OfChip::new(Chip::default());
    for offset in [0, 4, 12] {
        stores::<Other>(&log, offset, 7);
    }
    let words = || log.lend(Other, |block| block.image());
    stores::<Keeper>(&log, 4, 1);
    assert_eq!(words(), [7, 7, 0, 7]);
    stores::<Keeper>(&log, 4, 3);
    assert_eq!(words(), [0, 0x30, 0, 7]);
    assert_eq!(log.answers().resets.get(), 1);
    // Held, it is not erased again.
    log.lend(Other, |block| block.set(at(0), 5));
    stores::<Keeper>(&log, 4, 3);
    assert_eq!((words()[0], log.answers().resets.get()), (5, 1));
    stores::<Keeper>(&log, 4, 0);
    assert_eq!(loads::<Other>(&log, 4), 0x30);
}

/// What the hardware wrote before the reset is nobody's word behind it.
#[test]
#[should_panic(expected = "OTHER.MIXED is read, and nobody has said its bits 0x00000001")]
fn a_bit_of_the_hardware_s_is_unknown_again_behind_a_reset() {
    let log = OfChip::new(Chip::default());
    assert_eq!(loads::<Other>(&log, 8), 1);
    stores::<Keeper>(&log, 4, 3);
    stores::<Keeper>(&log, 4, 0);
    loads::<Other>(&log, 8);
}

/// A fill that a test says is every bit of every word, a gate's and a line's too: nothing is judged by them.
#[test]
fn a_filled_journal_says_nothing_of_its_gates() {
    for fill in [0, u32::MAX] {
        let log = OfChip::new(Chip::default());
        log.fill(fill);
        loads::<Keeper>(&log, 0);
        assert_eq!(loads::<Other>(&log, 4), fill);
    }
    // So with a keeper alone that the test filled.
    let log = OfChip::new(Chip::default());
    assert!(log.block(Region::of::<Keeper>(), 0).is_some());
    assert_eq!(loads::<Other>(&log, 4), 0x30);
}

/// Its own words, a store of which holds nothing.
struct Holds;

impl Answers for Holds {
    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        block.set(write.offset, write.before);
    }
}

#[test]
fn a_model_sees_the_word_that_a_write_found() {
    let log = log(Holds, 0x55);
    log.write_at(log.memory::<Unit>(), at(8), Width::Word, 9);
    assert_eq!(log.word(REGION, at(8)), Some(0x55));
    assert_eq!(log.accesses().len(), 1);
}

#[test]
fn what_stood_before_is_no_entry_and_no_model_is_told_of_it() {
    let log = log(Counter::default(), 0x55);
    log.lend(Unit, |block| {
        block.set(at(0), 7);
        block.put(at(8), 0xf0, 0xff);
        // Outside the block nothing is held.
        block.set(at(16), 1);
        assert_eq!(block.word(at(16)), 0);
    });
    assert_eq!(log.entries(), []);
    assert_eq!(log.answers().writes.get(), 0);
    let read = placed(&log).read::<0>();
    assert_eq!((read, log.word(REGION, at(8))), (7, Some(0xf5)));
}

#[test]
fn a_region_ends_inside_the_32_bit_space() {
    let base = Address::new(0xffff_fff0);
    assert!(Region::new("last", base, at(0xf)).is_some());
    assert_eq!(Region::new("past", base, at(0x10)), None);
}

#[test]
fn an_offset_mmio_hands_keeps_its_bits_below_2_32_and_its_low_32_above() {
    assert_eq!(handed(0), at(0));
    assert_eq!(handed(0xffff_fffc), at(0xffff_fffc));
    // Never handed, by mmio's contract and `Region::new`: what it would do.
    assert_eq!(handed(0x1_0000_0008), at(8));
}

#[test]
fn an_access_is_recorded_at_the_offset_mmio_hands() {
    let log = log(AsWritten, 0);
    log.store(log.memory::<Unit>(), 8, 3);
    assert_eq!(log.load_byte(log.memory::<Unit>(), 9), 0);
    assert_eq!(
        log.accesses(),
        [
            Access {
                region: REGION,
                offset: at(8),
                width: Width::Word,
                direction: Direction::Write,
                value: 3,
            },
            Access {
                region: REGION,
                offset: at(9),
                width: Width::Byte,
                direction: Direction::Read,
                value: 0,
            },
        ]
    );
}

/// A fence stands in the record where the code asked it, of whatever block,
/// and a run that lost one, made another or made it elsewhere parts from the
/// one that has it.
#[test]
fn a_fence_takes_its_place_among_the_accesses_and_parts_in_equality() {
    #[derive(Clone, Copy)]
    enum Run {
        Whole,
        Lost,
        Another,
        Elsewhere,
    }
    let run = |kind: Run| {
        move |log: &mut JournalLog<AsWritten>| {
            let mut block = placed(log);
            if matches!(kind, Run::Elsewhere) {
                block.order(Fence::MemoryThenDevice);
            }
            block.write::<0>(1);
            match kind {
                Run::Whole => block.order(Fence::MemoryThenDevice),
                Run::Another => block.order(Fence::All),
                Run::Lost | Run::Elsewhere => {}
            }
            block.write::<4>(2);
        }
    };
    let mut log = JournalLog::new(AsWritten);
    run(Run::Whole)(&mut log);
    let entries = log.entries();
    assert!(matches!(
        entries.as_slice(),
        [
            Entry::Access(_),
            Entry::Fence(Fence::MemoryThenDevice),
            Entry::Access(_),
        ]
    ));
    assert_eq!(log.accesses().len(), 2);
    let parts =
        |kind| compare_runs(|| AsWritten, run(Run::Whole), run(kind)).map(|parted| parted.index);
    assert_eq!(parts(Run::Whole), None);
    assert_eq!(parts(Run::Lost), Some(EntryIndex::new(1)));
    assert_eq!(parts(Run::Another), Some(EntryIndex::new(1)));
    assert_eq!(parts(Run::Elsewhere), Some(EntryIndex::new(0)));
}

/// The microseconds `micros` of the run's time.
const fn micros(micros: u64) -> RunDuration {
    RunDuration::from_micros(micros)
}

const fn limit(micros: u64) -> SettleLimit {
    match SettleLimit::new(oer_portable_time_values::Duration::from_micros(micros)) {
        Some(limit) => limit,
        None => panic!("a test's settle lies within the bound"),
    }
}

/// `wait` to its end, which its first poll is.
fn at_once(wait: impl Future<Output = ()>) {
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    assert!(core::pin::pin!(wait).poll(&mut context).is_ready());
}

/// The journal is the run's counter, clock and timer: what each wait asks
/// stands where it was asked, with its length; a conversion, a reading of the
/// clock and a wait nobody polled leave nothing.
#[test]
fn what_the_code_asks_of_time_stands_among_its_accesses() {
    use oer_portable_time_contracts_settle::{Settle, hold, settle};

    let log = log(AsWritten, 0);
    let mut block = placed(&log);
    block.write::<0>(1);
    hold(Settle::new(limit(2), &log));
    let polled = settle(Settle::new(limit(20), &log), || {
        (block.read::<0>() == 1).then_some(())
    });
    assert_eq!(polled, Ok(()));
    let _ = log.cycles(limit(5));
    let before = Clock::now(&log);
    let asked = before.checked_add(oer_portable_time_values::Duration::from_micros(50));
    let asked = asked.expect("the instant is in range");
    drop(log.wait_until(asked));
    at_once(log.wait_until(asked));
    assert_eq!(Clock::now(&log), asked);
    at_once(log.wait_until(before));
    assert_eq!(Clock::now(&log), asked, "an instant that had come");
    let entries: Vec<_> = log
        .entries()
        .into_iter()
        .map(|entry| match entry {
            Entry::Asked(asked) => Ok(asked),
            Entry::Access(access) => Err(access.direction),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        entries,
        [
            Err(Direction::Write),
            Ok(Asked::Hold(micros(2))),
            Ok(Asked::Poll(micros(20))),
            Err(Direction::Read),
            Ok(Asked::Wait(micros(50))),
            Ok(Asked::Wait(micros(0))),
        ]
    );
}

/// Two runs that ask another time part where they ask it: a hold gone, a
/// shorter one, a poll in its place.
#[test]
fn a_hold_that_is_lost_or_shorter_parts_two_runs() {
    use oer_portable_time_contracts_settle::{Settle, hold, settle};

    let run = |held: Option<u64>| {
        move |log: &mut JournalLog<AsWritten>| {
            let mut block = placed(log);
            block.write::<0>(1);
            if let Some(held) = held {
                hold(Settle::new(limit(held), log));
            }
            block.write::<4>(2);
        }
    };
    let polled = |log: &mut JournalLog<AsWritten>| {
        let mut block = placed(log);
        block.write::<0>(1);
        let _ = settle(Settle::new(limit(20), log), || Some(()));
        block.write::<4>(2);
    };
    assert_eq!(
        compare_runs(|| AsWritten, run(Some(20)), run(Some(20))),
        None
    );
    for (parted, second) in [
        (compare_runs(|| AsWritten, run(Some(20)), run(None)), None),
        (
            compare_runs(|| AsWritten, run(Some(20)), run(Some(19))),
            Some(Asked::Hold(micros(19))),
        ),
        (
            compare_runs(|| AsWritten, run(Some(20)), polled),
            Some(Asked::Poll(micros(20))),
        ),
    ] {
        let parted = parted.expect("the runs part");
        assert_eq!(parted.index, EntryIndex::new(1));
        assert_eq!(parted.first, Some(Entry::Asked(Asked::Hold(micros(20)))));
        if let Some(second) = second {
            assert_eq!(parted.second, Some(Entry::Asked(second)));
        }
    }
}

/// The readings of a clock that moves as it is read, by the time each gave.
fn readings<A: Answers>(log: &JournalLog<A>, count: usize) -> Vec<u64> {
    let clock = log.read_time();
    (0..count)
        .map(|_| Clock::<oer_portable_time_values::Monotonic>::now(&clock).as_micros())
        .collect()
}

/// Readings in a row are one entry, of the time from the first to the last, however many they are
/// and through however many clocks.
#[test]
fn readings_in_a_row_are_one_entry_of_the_time_they_lasted() {
    let log = log(AsWritten, 0);
    assert_eq!(readings(&log, 2), [0, 1]);
    assert_eq!(log.entries(), [Entry::Spun(micros(1))]);
    // What passes between two of them is of the same row.
    log.time().advance(RunDuration::from_micros(5));
    assert_eq!(readings(&log, 1), [7]);
    assert_eq!(log.entries(), [Entry::Spun(micros(7))]);
}

#[test]
fn one_reading_leaves_no_entry() {
    let log = log(AsWritten, 0);
    assert_eq!(readings(&log, 1), [0]);
    assert_eq!(
        (log.entries(), log.time().now()),
        (Vec::new(), RunInstant::from_micros(1))
    );
}

/// An entry between two readings ends their row, of whatever kind it is; the next row is its own,
/// at its own place.
#[test]
fn an_entry_between_two_readings_ends_their_row() {
    let log = log(AsWritten, 0);
    let mut block = placed(&log);
    readings(&log, 1);
    block.write::<0>(1);
    readings(&log, 1);
    log.held(micros(3));
    readings(&log, 1);
    assert_eq!(log.entries().len(), 2, "each reading stood alone");
    block.write::<0>(2);
    readings(&log, 3);
    block.write::<0>(3);
    readings(&log, 2);
    let spun: Vec<_> = log
        .entries()
        .into_iter()
        .enumerate()
        .filter_map(|(at, entry)| match entry {
            Entry::Spun(length) => Some((at, length)),
            _ => None,
        })
        .collect();
    assert_eq!(spun, [(3, micros(2)), (5, micros(1))]);
    // By the accesses before each, which a hold is none of.
    assert_eq!(log.spun_at(), [(2, micros(2)), (3, micros(1))]);
}

/// The facts of [`Unit`]'s first three words; its fourth is in none.
static FACTS: BlockFacts = BlockFacts {
    name: "UNIT",
    gates: &[],
    lines: &[],
    words: &[
        // A mixed word: the hardware's low byte has no value at the reset, its next one has.
        WordFacts {
            offset: at(0),
            name: "MIXED",
            hardware: 0xffff,
            triggers: 0,
            reset: 0x1234_5600,
            known: 0xffff_ff00,
            stands: false,
            opens: 0,
            erases: &[],
        },
        WordFacts {
            offset: at(4),
            name: "START",
            hardware: 0,
            triggers: 0x1,
            reset: 0x10,
            known: u32::MAX,
            stands: false,
            opens: 0,
            erases: &[],
        },
        WordFacts {
            offset: at(8),
            name: "PLAIN",
            hardware: 0,
            triggers: 0,
            reset: 0,
            known: 0,
            stands: false,
            opens: 0,
            erases: &[],
        },
    ],
};

/// The unit by its facts, whose model says the low byte of its first word where it knows one.
struct ByFacts {
    low: Option<u32>,
}

impl Answers for ByFacts {
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if let Some(low) = self.low
            && read.offset == at(0)
        {
            block.put(read.offset, 0xff, low);
        }
    }

    fn written(&self, _block: &mut BlockWords<'_>, _write: &Write) {}

    fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
        (region == REGION).then_some(&FACTS)
    }
}

/// The word of the unit at `offset` of `log`, read as the code reads it.
fn read(log: &JournalLog<ByFacts>, offset: Offset) -> u32 {
    let memory = Hook::memory::<Unit>(log);
    log.read_at(memory, offset, Width::Word)
}

/// `word` written there, as the code writes it.
fn write(log: &JournalLog<ByFacts>, offset: Offset, word: u32) {
    let memory = Hook::memory::<Unit>(log);
    log.write_at(memory, offset, Width::Word, word);
}

#[test]
fn a_memory_begins_at_the_reset_that_its_facts_give() {
    let log = JournalLog::new(ByFacts { low: Some(0x78) });
    assert_eq!(read(&log, at(0)), 0x1234_5678);
    assert_eq!(read(&log, at(4)), 0x10);
    // Bits that the code writes and whose reset nobody knows, and a word of no fact, begin at zero.
    assert_eq!([read(&log, at(8)), read(&log, at(12))], [0, 0]);
}

/// The fill that a test says is every bit of every word, whoever writes it.
#[test]
fn a_said_fill_stands_over_the_facts() {
    let log = JournalLog::new(ByFacts { low: None });
    log.fill(0xaaaa_aaaa);
    assert_eq!([read(&log, at(0)), read(&log, at(4))], [0xaaaa_aaaa; 2]);
}

/// No write reaches the hardware's bits, and what starts something holds nothing.
#[test]
fn a_write_leaves_what_the_facts_say() {
    let log = JournalLog::new(ByFacts { low: Some(0x78) });
    write(&log, at(0), 0xabcd_ffff);
    assert_eq!(read(&log, at(0)), 0xabcd_5678);
    write(&log, at(4), 0x21);
    assert_eq!(read(&log, at(4)), 0x20);
    let written = log.accesses().into_iter().map(|access| access.value);
    // The record holds what the code stored.
    assert_eq!(
        written.collect::<Vec<_>>(),
        [0xabcd_ffff, 0xabcd_5678, 0x21, 0x20]
    );
}

/// The refusal names the register, the bits, the model that has to say them and the step.
#[test]
#[should_panic(
    expected = "UNIT.MIXED is read, and nobody has said its bits 0x000000ff, which only the hardware writes: the \
                model of UNIT in `oer_portable_machine_model::tests::ByFacts` has to (in the step: a look)"
)]
fn a_read_of_a_bit_that_nobody_has_said_fails() {
    let log = JournalLog::new(ByFacts { low: None });
    log.label("a look");
    read(&log, at(0));
}

/// A byte's read asks for its own bits alone.
#[test]
fn a_byte_beside_the_unknown_one_is_read() {
    let log = JournalLog::new(ByFacts { low: None });
    let memory = Hook::memory::<Unit>(&log);
    assert_eq!(log.read_at(memory, at(1), Width::Byte), 0x56);
}

/// A test that says the words of a block says the bits that it changes, and those that it puts.
#[test]
fn what_a_test_lends_a_block_is_known() {
    let log = JournalLog::new(ByFacts { low: None });
    log.lend(Unit, |block| block.put(at(0), 0xff, 0));
    assert_eq!(read(&log, at(0)), 0x1234_5600);
}

/// A block alone begins from its facts at whatever region its test gives it.
#[test]
fn one_block_begins_from_its_facts() {
    let log = JournalLog::<_, Unmarked>::new(OneBlock(&FACTS));
    let memory = Hook::memory::<Unit>(&log);
    assert_eq!(log.read_at(memory, at(4), Width::Word), 0x10);
}

/// The second word's low half, as a typed reader gives a field.
fn low_half(probe: &Probe) -> u32 {
    Block::<Hooked<'_, Probe, Unit>, Pair>::hooked(probe).read::<4>() & 0xffff
}

/// The byte register at 9.
fn byte(probe: &Probe) -> u32 {
    Block::<Hooked<'_, Probe, Unit>, Pair>::hooked(probe).read_byte::<9>()
}

/// Each write of the register that is named, and of no other: by its place among all entries, and by the field.
#[test]
fn a_write_is_named_by_the_read_of_its_field() {
    let log = log(AsWritten, 0x55);
    let mut block = placed(&log);
    block.write::<0>(1);
    block.write::<4>(0xabcd_0002);
    block.order(Fence::All);
    block.read::<4>();
    block.write::<4>(0x1234_0002);
    block.write::<4>(3);
    assert_eq!(
        log.writes_of(low_half),
        [
            (EntryIndex::new(1), 2),
            (EntryIndex::new(4), 2),
            (EntryIndex::new(5), 3)
        ]
    );
    // The upper half's change is none of the field's.
    assert_eq!(
        log.changes_of(low_half),
        [(EntryIndex::new(1), 2), (EntryIndex::new(5), 3)]
    );
}

/// What a read finds is what stood before a write; a value that the hardware changed is no change of the code's.
#[test]
fn a_change_is_a_write_of_another_value_than_stood() {
    let log =
        JournalLog::<_, Unmarked>::new(|read: &Read| if read.word == 2 { 7 } else { read.word });
    log.fill(5);
    let mut block = placed(&log);
    block.read::<4>();
    block.write::<4>(5);
    block.write::<4>(2);
    block.read::<4>();
    block.write::<4>(7);
    assert_eq!(log.changes_of(low_half), [(EntryIndex::new(2), 2)]);
    assert_eq!(log.writes_of(low_half).len(), 3);
}

/// A byte's register is reached by its own octet: a store of the one beside it in the word is another's, and
/// a store of the whole word is its too.
#[test]
fn a_byte_is_named_by_its_own_lane() {
    let log = log(AsWritten, 0);
    placed(&log).write_byte::<9>(0x1ab);
    let memory = Hook::memory::<Unit>(&log);
    log.write_at(memory, at(8), Width::Byte, 0x11);
    log.write_at(memory, at(8), Width::Word, 0x0000_cd00);
    assert_eq!(
        log.writes_of(byte),
        [(EntryIndex::new(0), 0xab), (EntryIndex::new(2), 0xcd)]
    );
}

/// Another instance's register at the same offset is another's.
#[test]
fn a_register_is_named_with_its_instance() {
    struct Other;
    impl Instance for Other {
        const BASE: usize = 0x6000_2000;
        const BYTES: usize = 16;
    }
    let log = log(AsWritten, 0);
    placed(&log).write::<4>(1);
    let other = |probe: &Probe| Block::<Hooked<'_, Probe, Other>, Pair>::hooked(probe).read::<4>();
    assert_eq!(log.writes_of(other), []);
}

#[test]
#[should_panic(expected = "an access is named by one read or one store of one register")]
fn a_question_that_reads_two_registers_is_refused() {
    let log = log(AsWritten, 0);
    log.writes_of(|probe| {
        let block = Block::<Hooked<'_, Probe, Unit>, Pair>::hooked(probe);
        block.read::<0>() | block.read::<4>()
    });
}

#[test]
#[should_panic(expected = "an access is named by one read or one store of one register")]
fn a_question_that_reads_and_writes_is_refused() {
    let log = log(AsWritten, 0);
    log.writes_of(|probe| {
        let mut block = Block::<Hooked<'_, Probe, Unit>, Pair>::hooked(probe);
        block.write::<4>(1);
        block.read::<4>()
    });
}

/// The strobe of the first word, which nothing reads.
fn strobe(probe: &Probe) -> u32 {
    Block::<Hooked<'_, Probe, Unit>, Pair>::hooked(probe).write::<0>(1);
    0x57
}

/// A strobe is named by its store: a store of another value there is another's.
#[test]
fn a_strobe_is_named_by_its_own_store() {
    let log = log(AsWritten, 0);
    let mut block = placed(&log);
    block.write::<0>(1);
    block.write::<0>(2);
    block.read::<0>();
    assert_eq!(log.writes_of(strobe), [(EntryIndex::new(0), 0x57)]);
}

/// What the code stored, whole and in its order, whichever name comes first.
#[test]
fn a_record_is_told_by_its_names() {
    let log = log(AsWritten, 0);
    let mut block = placed(&log);
    block.write::<4>(5);
    block.read::<0>();
    block.write::<0>(1);
    block.write::<4>(6);
    assert_eq!(
        log.told(&[strobe, low_half]),
        [
            (EntryIndex::new(0), 5),
            (EntryIndex::new(2), 0x57),
            (EntryIndex::new(3), 6)
        ]
    );
}

#[test]
#[should_panic(expected = "a write is named by one of the test's accesses, and entry 1 by 0")]
fn a_write_that_nothing_names_fails() {
    let log = log(AsWritten, 0);
    let mut block = placed(&log);
    block.write::<4>(5);
    block.write::<0>(2);
    log.told(&[strobe, low_half]);
}

/// One access is read by a name, or is another's; its place is compared and gives no number.
#[test]
fn one_access_is_read_by_a_name() {
    let log = log(AsWritten, 0);
    let mut block = placed(&log);
    block.write::<4>(0xabcd_0002);
    block.read::<4>();
    block.write::<0>(1);
    let accesses = log.accesses();
    assert_eq!(accesses[0].by(low_half), Some(2));
    assert_eq!(accesses[2].by(low_half), None);
    assert_eq!(accesses[2].by(strobe), Some(0x57));
    assert_eq!(accesses[0].by(strobe), None);
    assert_eq!(accesses[0].place(), Place::of(low_half));
    assert_eq!(accesses[0].place(), Place::at(REGION, at(4)));
    assert_eq!(accesses[0], accesses[1].place().stores(0xabcd_0002));
    assert_ne!(accesses[0].place(), accesses[2].place());
    assert!(accesses[1].has_the_word_of(&accesses[0]));
    assert!(!accesses[2].has_the_word_of(&accesses[0]));
    let words = log.words();
    assert!(words.contains(&(Place::of(low_half), 0xabcd_0002)));
}

/// A record made once more on another journal leaves what it left, and is the same record.
#[test]
fn an_access_is_repeated_on_another_journal() {
    let ours = log(AsWritten, 0x55);
    let mut block = placed(&ours);
    block.write::<4>(7);
    block.write_byte::<9>(1);
    block.read::<4>();
    let again = log(AsWritten, 0x55);
    for access in ours.accesses() {
        again.repeat(&access);
    }
    assert_eq!(ours.entries(), again.entries());
    assert_eq!(again.stands_at(Place::of(low_half)), Some(7));
    assert_eq!(again.words(), ours.words());
}

/// A vendor's word stands at the register that is named, as the code's own store of it would.
#[test]
fn a_whole_word_is_stored_by_its_register_s_name() {
    let ours = log(AsWritten, 0x55);
    placed(&ours).write::<4>(0x1234_5678);
    let expected = log(AsWritten, 0x55);
    expected.store_whole(low_half, 0x1234_5678);
    assert_eq!(ours.entries(), expected.entries());
    assert_eq!(expected.word(REGION, at(4)), Some(0x1234_5678));
}

/// A store that a record says is lost behind a shut gate is recorded, holds nothing and reaches no model; its load
/// gives the word as it stood.
#[test]
fn a_store_that_a_model_knows_to_be_lost_holds_nothing() {
    struct Knows(Chip);
    impl Answers for Knows {
        fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}
        fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
            assert_eq!(write.region, Region::of::<Keeper>());
        }
        fn facts(&self, region: Region) -> Option<&'static BlockFacts> {
            self.0.facts(region)
        }
        fn lost_with_the_clock_shut(&self, region: Region, offset: Offset) -> bool {
            region == Region::of::<Other>() && offset == at(4)
        }
    }
    let log = JournalLog::<_, Unmarked>::new(Knows(Chip::default()));
    let (keeper, other) = (Hook::memory::<Keeper>(&log), Hook::memory::<Other>(&log));
    log.write_at(keeper, at(0), Width::Word, 0);
    log.write_at(other, at(4), Width::Word, 1);
    assert_eq!(log.read_at(other, at(4), Width::Word), 0x30);
    assert_eq!(log.accesses().len(), 3);
}

/// Two runs that made nothing agree about nothing.
#[test]
#[should_panic(expected = "the two runs made nothing: nothing was compared")]
fn two_runs_that_made_nothing_are_no_agreement() {
    compare_runs::<_, Unmarked>(|| AsWritten, |_| {}, |_| {});
}

/// And so with two views that keep nothing of what was made.
#[test]
#[should_panic(expected = "the two runs made nothing: nothing was compared")]
fn two_views_that_keep_nothing_are_no_agreement() {
    let writes = |log: &mut JournalLog<AsWritten>| placed(log).write::<0>(1);
    let nothing = |_: &[Entry<Unmarked>]| Vec::<(EntryIndex, Entry<Unmarked>)>::new();
    compare_runs_by(|| AsWritten, nothing, writes, writes);
}

/// A run against one that made nothing parts at the first entry.
#[test]
fn a_run_against_an_empty_one_is_a_difference() {
    let writes = |log: &mut JournalLog<AsWritten>| placed(log).write::<0>(1);
    let parted = compare_runs(|| AsWritten, writes, |_| {});
    assert_eq!(parted.map(|parted| parted.index), Some(EntryIndex::new(0)));
}

/// A difference names the register of each side by the facts, a byte of a word by the word's, and prints an access in
/// hexadecimal.
#[test]
fn a_difference_names_its_registers() {
    let run = |offset, value| {
        move |log: &mut OfChip| {
            stores::<Other>(log, 8, 3);
            stores::<Other>(log, offset, value);
        }
    };
    let parted = compare_runs(Chip::default, run(12, 0x20), run(4, 0x1000)).unwrap();
    assert_eq!(parted.index, EntryIndex::new(1));
    assert_eq!(parted.registers, [Some("STANDS"), Some("RESETS")]);
    let text = alloc::format!("{:?}", parted.first);
    assert!(text.contains("Write Other+0x00c 0x00000020"), "{text}");

    let byte = |log: &mut OfChip| {
        log.write_at(Hook::memory::<Other>(log), at(9), Width::Byte, 0xab);
    };
    let parted = compare_runs(Chip::default, byte, |_| {}).unwrap();
    assert_eq!(parted.registers, [Some("MIXED"), None]);
    let text = alloc::format!("{:?}", parted.first);
    assert!(text.contains("Other+0x009 0x000000ab (a byte)"), "{text}");
}
