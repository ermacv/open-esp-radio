use alloc::vec::Vec;
use core::cell::RefCell;

use oer_portable_mmio::{Block, HostTooSmall, Registers, sharing::Owned};

use super::*;

struct Words;

impl Registers for Words {
    type Sharing = Owned;
    const WORDS: &'static [usize] = &[0, 4];
    const BYTES: &'static [usize] = &[9];
}

/// The region of the tests' memory: 16 bytes at 0x6000_1000.
const REGION: Region = Region::new("block", 0x6000_1000, 16);
/// A region of 12 bytes at the same base, for the runs compared.
const TWELVE: Region = Region::new("block", 0x6000_1000, 12);

/// A journal with one memory of 16 bytes, every word `fill`.
fn log<A: Answers>(answers: A, fill: u32) -> (JournalLog<A>, JournalBlock) {
    let mut log = JournalLog::new(answers);
    let block = log.block(REGION, fill);
    (log, block)
}

#[test]
fn every_access_is_recorded_in_order_with_its_value() {
    let (log, memory) = log(AsWritten, 0x55);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
    block.write::<4>(0x1234_5678);
    let read = block.read::<4>();
    block.write_byte::<9>(0x1ab);
    let byte = block.read_byte::<9>();
    let first = block.read::<0>();
    assert_eq!((read, byte, first), (0x1234_5678, 0xab, 0x55));
    let access = |offset, width, direction, value| Access {
        region: REGION,
        offset,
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
    assert_eq!(log.word(REGION, 8), Some(0x0000_ab55));
}

#[test]
fn a_read_is_answered_by_the_tests_function_of_the_read_and_the_memory() {
    // Ready at the third read of word 0; word 4 answers what was written
    // to word 0 plus one.
    let answers = |read: &Read<'_>| match read.offset {
        0 if read.earlier >= 2 => 1,
        0 => 0,
        _ => read.word(REGION, 0).map_or(0, |word| word.wrapping_add(1)),
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
    let polls: Vec<u32> = (0..4).map(|_| block.read::<0>()).collect();
    assert_eq!(polls, [0, 0, 1, 1]);
    block.write::<0>(41);
    assert_eq!(block.read::<4>(), 42);
}

#[test]
fn a_read_counts_the_reads_of_its_word_since_the_word_s_last_write() {
    let seen = RefCell::new(Vec::new());
    let answers = |read: &Read<'_>| {
        seen.borrow_mut()
            .push((read.offset, read.earlier, read.since_write));
        0
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
    block.read::<0>();
    block.write::<0>(1);
    block.read::<0>();
    block.read::<4>();
    block.read::<0>();
    // A byte's write is a write of its word.
    block.write_byte::<9>(2);
    block.read_byte::<9>();
    block.write::<0>(3);
    block.read::<0>();
    assert_eq!(
        *seen.borrow(),
        [
            (0, 0, None),
            (0, 1, Some(0)),
            (4, 0, None),
            (0, 2, Some(1)),
            (9, 0, Some(0)),
            (0, 3, Some(0)),
        ]
    );
}

#[test]
fn a_read_counts_the_reads_of_its_word_since_another_word_s_last_write() {
    let seen = RefCell::new(Vec::new());
    let answers = |read: &Read<'_>| {
        seen.borrow_mut().push(read.since_write_of(0));
        0
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
    // Word 4 is the status, word 0 the command.
    block.read::<4>();
    block.write::<0>(1);
    block.read::<4>();
    block.read::<0>();
    block.read::<4>();
    // A write of another word is not the command's.
    block.write::<4>(2);
    block.read::<4>();
    block.write::<0>(3);
    block.read::<4>();
    assert_eq!(
        *seen.borrow(),
        [None, Some(0), Some(0), Some(1), Some(2), Some(0)]
    );
}

#[test]
fn blocks_over_one_memory_see_each_others_writes() {
    let (log, memory) = log(AsWritten, 0);
    let mut first = Block::<_, Words>::hooked(&log, memory).unwrap();
    let second = Block::<_, Words>::hooked(&log, memory).unwrap();
    first.write::<0>(7);
    assert_eq!(second.read::<0>(), 7);
    assert_eq!(log.accesses().len(), 2);
}

#[test]
fn a_memory_too_small_for_the_block_is_refused() {
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(Region::new("small", 0x6000_2000, 8), 0);
    assert_eq!(
        Block::<_, Words>::hooked(&log, memory).err(),
        Some(HostTooSmall {
            required: 12,
            available: 8,
        })
    );
}

#[test]
fn the_first_difference_names_the_first_access_where_two_runs_part() {
    let run = |value: u32| {
        let (log, memory) = log(AsWritten, 0);
        let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
        block.write::<0>(1);
        block.write::<4>(value);
        block.write::<0>(2);
        log.entries()
    };
    let write = |offset, value| Access {
        region: REGION,
        offset,
        width: Width::Word,
        direction: Direction::Write,
        value,
    };
    let (same, other) = (run(3), run(4));
    assert_eq!(first_difference(&same, &run(3)), None);
    let difference = first_difference(&same, &other).unwrap();
    assert_eq!(difference.index, 1);
    assert_eq!(difference.first, Some(Entry::Access(write(4, 3))));
    assert_eq!(difference.second, Some(Entry::Access(write(4, 4))));
    let shorter = &same[..2];
    assert_eq!(
        first_difference(&same, shorter),
        Some(Difference {
            index: 2,
            first: same.get(2).copied(),
            second: None,
            label: None,
        })
    );
}

#[test]
fn two_runs_over_the_same_answers_are_compared_by_their_journals() {
    let writes = |values: [u32; 2]| {
        move |log: &mut JournalLog<AsWritten>| {
            let memory = log.block(TWELVE, 0);
            let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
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
    assert_eq!(difference.index, 2);
    let access = |value| {
        Some(Entry::Access(Access {
            region: TWELVE,
            offset: 0,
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
    fn written(&self, write: &Write) {
        if write.offset / 4 == 0 {
            self.writes.set(self.writes.get().saturating_add(1));
            self.last_word.set(write.word);
        }
    }

    fn answer(&self, read: &Read<'_>) -> u32 {
        match read.offset {
            4 => self.writes.get(),
            _ => read.written(),
        }
    }
}

#[test]
fn a_model_is_told_of_each_write_after_the_memory_holds_it() {
    let (log, memory) = log(Counter::default(), 0x55);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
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
        let memory = log.block(TWELVE, 0);
        let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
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
            let memory = log.block(TWELVE, 0);
            let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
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
        region: TWELVE,
        offset: 0,
        width: Width::Word,
        direction: Direction::Write,
        value: 1,
    };
    let read = Access {
        offset: 4,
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
            2,
            Some(Entry::Mark(Settle(2))),
            Some(Entry::Mark(Settle(3)))
        )
    );
    let other_place = compare_runs(|| AsWritten, run(2, false), run(2, true)).unwrap();
    assert_eq!(
        (other_place.index, other_place.first, other_place.second),
        (2, Some(Entry::Mark(Settle(2))), Some(Entry::Access(read)))
    );
    // A mark after the last access ends the record.
    let mut after = JournalLog::<_, Settle>::marked(AsWritten);
    run(2, true)(&mut after);
    assert_eq!(after.entries().last(), Some(&Entry::Mark(Settle(2))));
}

#[test]
fn a_difference_names_the_step_it_lies_in_and_labels_are_not_entries() {
    let procedure = |log: &mut JournalLog<AsWritten>| {
        let memory = log.block(TWELVE, 0);
        let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
        block.write::<0>(1);
        block.write::<4>(2);
        block.write::<0>(4);
    };
    let expectation = |last: u32| {
        move |log: &mut JournalLog<AsWritten>| {
            let memory = log.block(TWELVE, 0);
            let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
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
        (2, Some("parameter and end"))
    );
    // The first run's label where the second has none.
    let difference = compare_runs(|| AsWritten, expectation(5), procedure).unwrap();
    assert_eq!(difference.label, Some("parameter and end"));
    let before = compare_runs(
        || AsWritten,
        |log: &mut JournalLog<AsWritten>| {
            let memory = log.block(TWELVE, 0);
            let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
            block.write::<0>(9);
        },
        expectation(4),
    )
    .unwrap();
    assert_eq!((before.index, before.label), (0, Some("start")));
}

#[test]
fn a_journal_gives_the_placed_region_that_holds_an_address() {
    let mut log = JournalLog::new(AsWritten);
    let low = Region::new("low", 0x6000_0000, 0x10);
    let high = Region::new("high", 0x6000_0100, 8);
    log.block(low, 0);
    log.block(high, 0);
    // Each region's first and last byte; the byte past each; below both.
    assert_eq!(log.region_at(0x6000_0000), Some(low));
    assert_eq!(log.region_at(0x6000_000f), Some(low));
    assert_eq!(log.region_at(0x6000_0010), None);
    assert_eq!(log.region_at(0x6000_0100), Some(high));
    assert_eq!(log.region_at(0x6000_0107), Some(high));
    assert_eq!(log.region_at(0x6000_0108), None);
    assert_eq!(log.region_at(0x5fff_ffff), None);
    // A region not placed is not given.
    assert_eq!(JournalLog::new(AsWritten).region_at(0x6000_0000), None);
}

#[test]
fn a_journal_gives_the_memory_and_offset_that_hold_an_address() {
    let mut log = JournalLog::new(AsWritten);
    let low = log.block(Region::new("low", 0x6000_0000, 0x10), 0);
    let high = log.block(Region::new("high", 0x6000_0100, 8), 0);
    assert_eq!(log.block_at(0x6000_0000), Some((low, 0)));
    assert_eq!(log.block_at(0x6000_000f), Some((low, 0xf)));
    assert_eq!(log.block_at(0x6000_0010), None);
    assert_eq!(log.block_at(0x6000_0104), Some((high, 4)));
    assert_eq!(log.block_at(0x6000_0108), None);
    assert_eq!(log.block_at(0x5fff_ffff), None);
    // An access by the memory found reaches the word at that offset.
    log.store(high, 4, 7);
    assert_eq!(log.word(Region::new("high", 0x6000_0100, 8), 4), Some(7));
}

#[test]
fn two_regions_at_one_base_are_two_memories() {
    // The same base and bytes with another name is another region: a model
    // compares regions, and the name is part of the value.
    let mut log = JournalLog::new(AsWritten);
    let one = Region::new("one", 0x6000_0000, 8);
    let other = Region::new("other", 0x6000_0000, 8);
    log.block(one, 0);
    log.block(other, 7);
    assert_eq!(log.word(one, 0), Some(0));
    assert_eq!(log.word(other, 0), Some(7));
    assert_eq!(
        (one.name(), one.base(), one.bytes()),
        ("one", 0x6000_0000, 8)
    );
}

/// The view of the tests: each write's value, its source entry's index.
fn writes_only(entries: &[Entry<Settle>]) -> Vec<(usize, Entry<u32>)> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| match entry {
            Entry::Access(access) if access.direction == Direction::Write => {
                Some((at, Entry::Mark(access.value)))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn two_runs_compared_by_a_view_part_where_the_views_part_with_its_step() {
    let run = |last: u32, read: bool| {
        move |log: &mut JournalLog<AsWritten, Settle>| {
            let memory = log.block(TWELVE, 0);
            let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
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
            index: 2,
            first: Some(Entry::Mark(3)),
            second: Some(Entry::Mark(4)),
            label: Some("third"),
        })
    );
    // One view ends early: the step is the longer run's.
    let shorter = |log: &mut JournalLog<AsWritten, Settle>| {
        let memory = log.block(TWELVE, 0);
        let mut block = Block::<_, Words>::hooked(log, memory).unwrap();
        log.label("only");
        block.write::<0>(1);
    };
    assert_eq!(
        compare_runs_by(|| AsWritten, writes_only, run(3, false), shorter),
        Some(Difference {
            index: 1,
            first: Some(Entry::Mark(2)),
            second: None,
            label: Some("second"),
        })
    );
}

#[test]
fn a_byte_write_keeps_every_other_byte_of_its_word() {
    let (log, memory) = log(AsWritten, 0x5555_5555);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
    block.write_byte::<9>(0xab);
    assert_eq!(log.word(REGION, 8), Some(0x5555_ab55));
}

#[test]
fn a_read_sees_the_words_and_the_history_of_its_memory() {
    // Word 0 written 1, word 4 written 2; the read of word 8 answers the
    // word at 4, and how many accesses came before it.
    let answers = |read: &Read<'_>| match read.offset {
        8 => read.word(REGION, 4).unwrap_or(0) * 100 + u32::try_from(read.history().len()).unwrap(),
        _ => read.written(),
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, WordsTo8>::hooked(&log, memory).unwrap();
    block.write::<0>(1);
    block.write::<4>(2);
    assert_eq!(block.read::<8>(), 202);
}

#[test]
fn reads_since_the_write_of_another_word_count_this_word_s_reads() {
    // Word 4 written, then two reads of word 8 and one of word 0; the
    // third read of word 8 sees two of its word since the write of word 4.
    let answers = |read: &Read<'_>| match read.offset {
        8 => read.since_write_of(4).map_or(99, |reads| reads),
        _ => 0,
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, WordsTo8>::hooked(&log, memory).unwrap();
    block.write::<4>(1);
    let first = block.read::<8>();
    block.read::<0>();
    let second = block.read::<8>();
    let third = block.read::<8>();
    assert_eq!((first, second, third), (0, 1, 2));
}

struct WordsTo8;

impl Registers for WordsTo8 {
    type Sharing = Owned;
    const WORDS: &'static [usize] = &[0, 4, 8];
    const BYTES: &'static [usize] = &[];
}

/// What a model saw of the run's time: each write's, and each read's with
/// its word's last write and word 0's.
#[derive(Default)]
struct Clocked {
    writes: RefCell<Vec<(usize, u32)>>,
    reads: RefCell<Vec<ClockedRead>>,
}

/// A read's offset, its time, its word's last write, word 0's and word 4's.
type ClockedRead = (usize, u32, Option<u32>, Option<u32>, Option<u32>);

impl Answers for Clocked {
    fn written(&self, write: &Write) {
        self.writes.borrow_mut().push((write.offset, write.now));
    }

    fn answer(&self, read: &Read<'_>) -> u32 {
        self.reads.borrow_mut().push((
            read.offset,
            read.now,
            read.written_at,
            read.written_at_of(0),
            read.written_at_of(4),
        ));
        0
    }
}

#[test]
fn a_run_s_time_starts_at_zero_and_moves_only_when_moved() {
    let (log, memory) = log(AsWritten, 0);
    assert_eq!(log.time().now(), 0);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
    block.write::<0>(1);
    block.read::<0>();
    assert_eq!(log.time().now(), 0);
    log.time().advance(10);
    assert_eq!(log.time().now(), 10);
}

#[test]
fn each_access_carries_the_run_s_time_and_its_word_s_last_write() {
    let (log, memory) = log(Clocked::default(), 0);
    let mut block = Block::<_, Words>::hooked(&log, memory).unwrap();
    // Nothing written yet at 0 µs.
    block.read::<4>();
    log.time().advance(3);
    block.write::<0>(1);
    log.time().advance(4);
    block.read::<4>();
    block.read::<0>();
    // A byte's write is a write of its word, at its own time.
    log.time().advance(2);
    block.write_byte::<9>(5);
    block.read_byte::<9>();
    // Another write of word 0 moves its time; no access moves the run's.
    block.write::<0>(2);
    block.read::<4>();
    // Word 4's own write, seen from word 0 by its offset.
    log.time().advance(1);
    block.write::<4>(6);
    block.read::<0>();
    assert_eq!(
        *log.answers().writes.borrow(),
        [(0, 3), (9, 9), (0, 9), (4, 10)]
    );
    assert_eq!(
        *log.answers().reads.borrow(),
        [
            (4, 0, None, None, None),
            (4, 7, None, Some(3), None),
            (0, 7, Some(3), Some(3), None),
            (9, 9, Some(9), Some(3), None),
            (4, 9, None, Some(9), None),
            (0, 10, Some(9), Some(9), Some(10)),
        ]
    );
    assert_eq!(log.time().now(), 10);
}

#[test]
fn each_run_compared_has_a_time_of_its_own() {
    let seen = RefCell::new(Vec::new());
    let difference = compare_runs(
        AsWritten::default,
        |log: &mut JournalLog<AsWritten>| {
            log.time().advance(5);
            seen.borrow_mut().push(log.time().now());
        },
        |log| seen.borrow_mut().push(log.time().now()),
    );
    assert_eq!(difference, None);
    assert_eq!(*seen.borrow(), [5, 0]);
}
