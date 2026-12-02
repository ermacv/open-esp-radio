use super::*;
use crate::sharing::Owned;

struct Words;

impl Registers for Words {
    type Sharing = Owned;
    const WORDS: &'static [usize] = &[0, 4];
    const BYTES: &'static [usize] = &[9];
}

/// A journal with one memory of 16 bytes, every word `fill`.
fn log<A: Answers>(answers: A, fill: u32) -> (JournalLog<A>, JournalBlock) {
    let mut log = JournalLog::new(answers);
    let block = log.block("block", 16, fill);
    (log, block)
}

#[test]
fn every_access_is_recorded_in_order_with_its_value() {
    let (log, memory) = log(AsWritten, 0x55);
    let mut block = Block::<_, Words>::journal(&log, memory).unwrap();
    block.write::<4>(0x1234_5678);
    let read = block.read::<4>();
    block.write_byte::<9>(0x1ab);
    let byte = block.read_byte::<9>();
    let first = block.read::<0>();
    assert_eq!((read, byte, first), (0x1234_5678, 0xab, 0x55));
    let access = |offset, width, direction, value| Access {
        block: "block",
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
    assert_eq!(log.word("block", 8), Some(0x0000_ab55));
}

#[test]
fn a_read_is_answered_by_the_tests_function_of_the_read_and_the_memory() {
    // Ready at the third read of word 0; word 4 answers what was written
    // to word 0 plus one.
    let answers = |read: &Read<'_>| match read.offset {
        0 if read.earlier >= 2 => 1,
        0 => 0,
        _ => read.word("block", 0).map_or(0, |word| word.wrapping_add(1)),
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, Words>::journal(&log, memory).unwrap();
    let polls: Vec<u32> = (0..4).map(|_| block.read::<0>()).collect();
    assert_eq!(polls, [0, 0, 1, 1]);
    block.write::<0>(41);
    assert_eq!(block.read::<4>(), 42);
}

#[test]
fn a_read_counts_the_reads_of_its_word_since_the_word_s_last_write() {
    let seen = core::cell::RefCell::new(Vec::new());
    let answers = |read: &Read<'_>| {
        seen.borrow_mut()
            .push((read.offset, read.earlier, read.since_write));
        0
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, Words>::journal(&log, memory).unwrap();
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
    let seen = core::cell::RefCell::new(Vec::new());
    let answers = |read: &Read<'_>| {
        seen.borrow_mut().push(read.since_write_of(0));
        0
    };
    let (log, memory) = log(answers, 0);
    let mut block = Block::<_, Words>::journal(&log, memory).unwrap();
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
    let mut first = Block::<_, Words>::journal(&log, memory).unwrap();
    let second = Block::<_, Words>::journal(&log, memory).unwrap();
    first.write::<0>(7);
    assert_eq!(second.read::<0>(), 7);
    assert_eq!(log.accesses().len(), 2);
}

#[test]
fn a_memory_too_small_for_the_block_is_refused() {
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block("small", 8, 0);
    assert_eq!(
        Block::<_, Words>::journal(&log, memory).err(),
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
        let mut block = Block::<_, Words>::journal(&log, memory).unwrap();
        block.write::<0>(1);
        block.write::<4>(value);
        block.write::<0>(2);
        log.accesses()
    };
    let (same, other) = (run(3), run(4));
    assert_eq!(first_difference(&same, &run(3)), None);
    let difference = first_difference(&same, &other).unwrap();
    assert_eq!(difference.index, 1);
    assert_eq!(difference.first.map(|access| access.value), Some(3));
    assert_eq!(difference.second.map(|access| access.value), Some(4));
    let shorter = &same[..2];
    assert_eq!(
        first_difference(&same, shorter),
        Some(Difference {
            index: 2,
            first: same.get(2).copied(),
            second: None,
        })
    );
}

#[test]
fn two_runs_over_the_same_answers_are_compared_by_their_journals() {
    let writes = |values: [u32; 2]| {
        move |log: &mut JournalLog<AsWritten>| {
            let memory = log.block("block", 12, 0);
            let mut block = Block::<_, Words>::journal(log, memory).unwrap();
            block.write::<0>(values[0]);
            let _ = block.read::<4>();
            block.write::<0>(values[1]);
        }
    };
    assert_eq!(
        compare_runs(AsWritten, writes([1, 2]), writes([1, 2])),
        None
    );
    let difference = compare_runs(AsWritten, writes([1, 2]), writes([1, 3])).unwrap();
    assert_eq!(difference.index, 2);
    let (first, second) = (difference.first.unwrap(), difference.second.unwrap());
    assert_eq!((first.block, first.offset), ("block", 0));
    assert_eq!((second.block, second.offset), ("block", 0));
    assert_eq!((first.value, second.value), (2, 3));
}
