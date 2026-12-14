//! The bus's rules, through `Bus`, without an image; the run's set-up.

use super::*;
use oer_tools_test_journal::{Access, AsWritten, Direction, Entry, Region};

const STATUS: Region = Region::new("status", 0x6000_0000, 0x10);
/// The held function's address in these tests.
const HOLD: u32 = 0x4000_1000;
const CODE: u32 = 0x4000_0100;
/// The calls of these tests: the hold alone.
const HELD: Calls<'static> = Calls {
    hold: Some(HOLD),
    answered: &[],
    marked: &[],
    span: None,
    paired: &[],
    overridden: &[],
};
/// No call taken.
const NOTHING: Calls<'static> = Calls {
    hold: None,
    answered: &[],
    marked: &[],
    span: None,
    paired: &[],
    overridden: &[],
};
/// An answered function's address in these tests, and its answer.
const ANSWERED: (u32, u32) = (0x4000_2000, 40);

fn log() -> JournalLog<AsWritten, Mark> {
    let mut log = JournalLog::marked(AsWritten);
    log.block(STATUS, 0x55);
    log
}

fn read(offset: usize) -> Entry<Mark> {
    Entry::Access(Access {
        region: STATUS,
        offset,
        width: oer_tools_test_journal::Width::Word,
        direction: Direction::Read,
        value: 0x55,
    })
}

#[test]
fn a_half_word_is_refused_and_leaves_nothing() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(&log, HELD, &mut quiet);
    assert_eq!(
        bus.load(0x6000_0004, Width::Half, CODE, Repeat::Changed),
        Loaded::Refused
    );
    assert_eq!(
        bus.store(0x6000_0004, Width::Half, 1, CODE),
        Stored::Refused
    );
    assert_eq!(log.entries(), []);
    assert_eq!(bus.labels, []);
}

#[test]
fn an_address_no_memory_holds_is_not_the_bus_s() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(&log, HELD, &mut quiet);
    for address in [0x5fff_fffc, 0x6000_0010, 0x7000_0000] {
        assert_eq!(
            bus.load(address, Width::Word, CODE, Repeat::Changed),
            Loaded::NotMine
        );
        assert_eq!(bus.store(address, Width::Word, 1, CODE), Stored::NotMine);
    }
    assert_eq!(log.entries(), []);
}

#[test]
fn a_repeat_moves_one_microsecond_is_answered_and_counted_not_recorded() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(&log, HELD, &mut quiet);
    assert_eq!(
        bus.load(0x6000_0008, Width::Word, CODE, Repeat::Changed),
        Loaded::Value(0x55)
    );
    assert_eq!(log.time().now(), 0, "a first read moves no time");
    assert_eq!(
        bus.load(0x6000_0008, Width::Word, CODE, Repeat::Unchanged),
        Loaded::Value(0x55)
    );
    assert_eq!(
        bus.load(0x6000_0008, Width::Word, CODE, Repeat::Unchanged),
        Loaded::Value(0x55)
    );
    assert_eq!(log.time().now(), 2);
    // The samples are not recorded: their count is, before the next entry.
    assert_eq!(log.entries(), [read(8)]);
    assert_eq!(bus.store(0x6000_0004, Width::Word, 1, CODE), Stored::Done);
    let entries = log.entries();
    assert_eq!(
        entries.get(..2),
        Some(&[read(8), Entry::Mark(Mark::Samples(2))][..])
    );
    assert_eq!(entries.len(), 3);
    // One address, one label, from the first entry.
    assert_eq!(bus.labels, [(0, CODE)]);
}

#[test]
fn a_repeat_of_another_word_than_the_last_read_is_recorded_as_a_read() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(&log, HELD, &mut quiet);
    bus.load(0x6000_0008, Width::Word, CODE, Repeat::Changed);
    assert_eq!(
        bus.load(0x6000_000c, Width::Word, CODE, Repeat::Unchanged),
        Loaded::Value(0x55)
    );
    assert_eq!(log.entries(), [read(8), read(12)]);
    assert_eq!(log.time().now(), 0, "no sample moved the time");
    // After a store, no read waits: a repeat is recorded.
    bus.store(0x6000_0004, Width::Word, 1, CODE);
    bus.load(0x6000_000c, Width::Word, CODE, Repeat::Unchanged);
    assert_eq!(log.entries().len(), 4);
}

#[test]
fn the_samples_a_run_ends_in_are_marked_at_its_end() {
    use oer_tools_analysis_riscv_execute::{Contents, Memory, Segment};
    // `lw a1, 8(a0)` and a jump back to it: a wait that never ends.
    let load = (8 << 20) | (10 << 15) | (0b010 << 12) | (11 << 7) | 0x03;
    let back: u32 = 0xffdf_f06f; // `jal x0, -4`
    let bytes = [load, back]
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let memory = Memory::new(vec![
        Segment::new(CODE, Contents::Code(bytes)),
        Segment::stack(0x3000_0000, 0x100),
    ])
    .unwrap();
    let image = Image::of(memory, 0x3000_0100);
    let log = log();
    let run = run(
        &image,
        CODE,
        &[(Reg::A0, 0x6000_0000)],
        NOTHING,
        &log,
        &mut |_, _| {},
    );
    assert!(
        matches!(
            run.ended,
            Ended::Stopped {
                stop: Stop::Budget,
                ..
            }
        ),
        "{:?}",
        run.ended
    );
    let entries = log.entries();
    assert_eq!(entries.first(), Some(&read(8)));
    assert!(
        matches!(entries.get(1), Some(Entry::Mark(Mark::Samples(samples))) if *samples > 1_000_000),
        "{entries:?}"
    );
    assert_eq!(entries.len(), 2);
}

#[test]
fn a_hold_is_marked_moves_its_microseconds_and_is_taken() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(&log, HELD, &mut quiet);
    let mut registers = Registers::new();
    registers.set(Reg::A0, 7);
    // A `jal` of four bytes at CODE + 2 links CODE + 6; the label is the
    // address two bytes before the link.
    registers.set(Reg::RA, CODE.wrapping_add(6));
    assert_eq!(bus.call(HOLD, &mut registers), Called::Taken);
    assert_eq!(log.time().now(), 7);
    assert_eq!(log.entries(), [Entry::Mark(Mark::Hold(7))]);
    assert_eq!(bus.labels, [(0, CODE.wrapping_add(4))]);
    // A store after it is the next entry, from another address.
    assert_eq!(
        bus.store(0x6000_0000, Width::Word, 1, CODE.wrapping_add(8)),
        Stored::Done
    );
    assert_eq!(
        bus.labels,
        [(0, CODE.wrapping_add(4)), (1, CODE.wrapping_add(8))]
    );
}

#[test]
fn a_hold_whose_argument_is_unset_and_another_call_are_not_taken() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(&log, HELD, &mut quiet);
    let mut registers = Registers::new();
    registers.set(Reg::RA, CODE);
    assert_eq!(bus.call(HOLD, &mut registers), Called::NotTaken);
    registers.set(Reg::A0, 7);
    assert_eq!(
        bus.call(HOLD.wrapping_add(4), &mut registers),
        Called::NotTaken
    );
    // A run without a held function takes no call.
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut without = JournalBus::new(&log, NOTHING, &mut quiet);
    assert_eq!(without.call(HOLD, &mut registers), Called::NotTaken);
    assert_eq!(log.time().now(), 0);
    assert_eq!(log.entries(), []);
}

#[test]
fn an_answered_call_gives_its_answer_in_a0_and_marks_nothing() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(
        &log,
        Calls {
            hold: Some(HOLD),
            answered: &[ANSWERED],
            marked: &[],
            span: None,
            paired: &[],
            overridden: &[],
        },
        &mut quiet,
    );
    let mut registers = Registers::new();
    registers.set(Reg::RA, CODE);
    assert_eq!(bus.call(ANSWERED.0, &mut registers), Called::Taken);
    assert_eq!(registers.get(Reg::A0), Some(ANSWERED.1));
    assert_eq!(log.time().now(), 0);
    assert_eq!(log.entries(), []);
    assert_eq!(bus.labels, []);
    // Another address is not answered, and the hold is still a hold.
    assert_eq!(
        bus.call(ANSWERED.0.wrapping_add(4), &mut registers),
        Called::NotTaken
    );
    assert_eq!(bus.call(HOLD, &mut registers), Called::Taken);
    assert_eq!(log.entries(), [Entry::Mark(Mark::Hold(ANSWERED.1))]);
}

#[test]
fn a_byte_is_read_and_written_in_its_place_and_the_rest_of_its_word_is_kept() {
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(&log, HELD, &mut quiet);
    assert_eq!(
        bus.store(0x6000_0004, Width::Word, 0x1122_3344, CODE),
        Stored::Done
    );
    // Each byte of the word, little-endian.
    for (byte, value) in [0_u32, 1, 2, 3].into_iter().zip([0x44, 0x33, 0x22, 0x11]) {
        assert_eq!(
            bus.load(0x6000_0004 + byte, Width::Byte, CODE, Repeat::Changed),
            Loaded::Value(value),
            "byte {byte}"
        );
    }
    // A byte stored into the third byte changes it alone.
    assert_eq!(
        bus.store(0x6000_0006, Width::Byte, 0xab, CODE),
        Stored::Done
    );
    assert_eq!(log.word(STATUS, 4), Some(0x11ab_3344));
    assert_eq!(
        bus.load(0x6000_0006, Width::Byte, CODE, Repeat::Changed),
        Loaded::Value(0xab)
    );
    // The word beside it is untouched.
    assert_eq!(log.word(STATUS, 0), Some(0x55));
    assert_eq!(log.word(STATUS, 8), Some(0x55));
}

#[test]
fn each_argument_is_given_in_its_register() {
    use oer_tools_analysis_riscv_execute::{Contents, Memory, Segment};

    // `lw t0, 0(a2)`: the first instruction reads where the third
    // argument points, which no segment and no block holds.
    let load = 0x0006_2283_u32;
    let memory = Memory::new(vec![
        Segment::new(CODE, Contents::Code(load.to_le_bytes().to_vec())),
        Segment::stack(0x3000_0000, 0x100),
    ])
    .unwrap();
    let image = Image::of(memory, 0x3000_0100);
    let arguments = [
        (Reg::A0, 0x7000_0000),
        (Reg::A1, 0x7100_0000),
        (Reg::constant::<12>(), 0x7200_0000),
    ];
    let run = run(&image, CODE, &arguments, NOTHING, &log(), &mut |_, _| {});
    assert!(
        matches!(
            run.ended,
            Ended::Stopped {
                pc: CODE,
                stop: Stop::Unmapped {
                    address: 0x7200_0000,
                    ..
                },
                steps: 0,
            }
        ),
        "{:?}",
        run.ended
    );
}

/// `sw rs2, offset(a0)`.
fn store_at_a0(rs2: Reg, offset: u32) -> u32 {
    let rs2 = u32::from(rs2.number());
    ((offset >> 5) << 25) | (rs2 << 20) | (10 << 15) | (0b010 << 12) | ((offset & 0x1f) << 7) | 0x23
}

#[test]
fn the_saved_registers_hold_their_marks_and_sp_the_stack_s_top_at_the_first_instruction() {
    use oer_tools_analysis_riscv_execute::{Contents, Memory, Segment};

    const STACK_TOP: u32 = 0x3000_0100;
    const SAVED_AT: Region = Region::new("saved", 0x6100_0000, 0x40);
    // The function stores `ra` and each saved register, in `saved()`'s order,
    // to the block `a0` points to, then returns: what it stores is what
    // the set-up gave it before its first instruction.
    let mut code = vec![store_at_a0(Reg::RA, 0)];
    code.extend(
        saved()
            .zip((4_u32..).step_by(4))
            .map(|(register, offset)| store_at_a0(register, offset)),
    );
    // `ret`: `jalr x0, 0(ra)`.
    code.push(0x0000_8067);
    let bytes = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let memory = Memory::new(vec![
        Segment::new(CODE, Contents::Code(bytes)),
        Segment::stack(0x3000_0000, 0x100),
    ])
    .unwrap();
    let image = Image::of(memory, STACK_TOP);
    let mut log = JournalLog::marked(AsWritten);
    log.block(SAVED_AT, 0);
    let run = run(
        &image,
        CODE,
        &[(Reg::A0, 0x6100_0000)],
        NOTHING,
        &log,
        &mut |_, _| {},
    );
    assert!(
        matches!(run.ended, Ended::Returned { .. }),
        "{:?}",
        run.ended
    );
    assert_eq!(log.word(SAVED_AT, 0), Some(SENTINEL), "ra");
    assert_eq!(log.word(SAVED_AT, 4), Some(STACK_TOP), "sp");
    let marks: Vec<(u8, Option<u32>)> = saved()
        .zip((4_usize..).step_by(4))
        .skip(1)
        .map(|(register, offset)| (register.number(), log.word(SAVED_AT, offset)))
        .collect();
    let expected: Vec<(u8, Option<u32>)> = [8_u8, 9, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27]
        .into_iter()
        .map(|number| (number, Some(0x5eed_0000 | u32::from(number))))
        .collect();
    assert_eq!(marks, expected);
}

#[test]
fn the_second_entry_runs_from_the_memory_the_first_left_on_one_journal() {
    use oer_tools_analysis_riscv_execute::{Contents, Memory, Segment};

    const DATA: u32 = 0x3000_0200;
    const SECOND: u32 = CODE + 0x40;
    const OUT: Region = Region::new("out", 0x6100_0000, 0x10);
    // `sw a1, offset(a2)`.
    let store_at_a2 = |offset: u32| (offset << 7) | (11 << 20) | (12 << 15) | (0b010 << 12) | 0x23;
    // `lw a1, 0(a0)`.
    let load_a1 = (10 << 15) | (0b010 << 12) | (11 << 7) | 0x03;
    const RET: u32 = 0x0000_8067;
    // The first keeps `a1` in RAM and tells the block; the second reads
    // it back from RAM and tells the block again.
    let first = [store_at_a0(Reg::A1, 0), store_at_a2(0), RET];
    let mut code: Vec<u32> = first.to_vec();
    code.resize(0x10, 0);
    code.extend([load_a1, store_at_a2(4), RET]);
    let bytes = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let memory = Memory::new(vec![
        Segment::new(CODE, Contents::Code(bytes)),
        Segment::stack(0x3000_0000, 0x100),
        Segment::new(DATA, Contents::Data(vec![0; 4])),
    ])
    .unwrap();
    let image = Image::of(memory, 0x3000_0100);
    let mut log = JournalLog::marked(AsWritten);
    log.block(OUT, 0);
    let a2 = (Reg::constant::<12>(), 0x6100_0000);
    let given = core::cell::Cell::new(None);
    let (ran, second) = run_after(
        &image,
        (CODE, &[(Reg::A0, DATA), (Reg::A1, 0x1234), a2]),
        &[],
        (SECOND, |memory: &Memory| {
            // The arguments are read from the memory the first left.
            given.set(memory.read(DATA, 4));
            vec![(Reg::A0, DATA), a2]
        }),
        NOTHING,
        &log,
        &mut |_, _| {},
    );
    assert!(
        matches!(ran.ended, Ended::Returned { .. }),
        "{:?}",
        ran.ended
    );
    let second = second.expect("the first returned");
    assert!(
        matches!(second.run.ended, Ended::Returned { .. }),
        "{:?}",
        second.run.ended
    );
    // The second read what the first left in RAM, and was given it.
    assert_eq!(log.word(OUT, 4), Some(0x1234));
    assert_eq!(given.take(), Some(0x1234_u32.to_le_bytes().to_vec()));
    // The first made one entry; the second's begin after it.
    assert_eq!(second.begins, 1);
    assert_eq!(log.entries().len(), 2);
    // The image's own memory is as it was: each chain starts from it.
    assert_eq!(image.memory.read(DATA, 4), Some(vec![0; 4]));

    // A first entry that stops runs no second.
    let stopped = JournalLog::marked(AsWritten);
    let (ran, second) = run_after(
        &image,
        (CODE, &[(Reg::A0, 0x7000_0000), (Reg::A1, 1), a2]),
        &[],
        (SECOND, |_: &Memory| vec![(Reg::A0, DATA), a2]),
        NOTHING,
        &stopped,
        &mut |_, _| {},
    );
    assert!(
        matches!(ran.ended, Ended::Stopped { .. }),
        "{:?}",
        ran.ended
    );
    assert!(second.is_none());
}

#[test]
fn an_entry_between_runs_from_the_first_s_memory_and_leaves_its_own_to_the_second() {
    use oer_tools_analysis_riscv_execute::{Contents, Memory, Segment};

    const DATA: u32 = 0x3000_0200;
    const BETWEEN: u32 = CODE + 0x20;
    const SECOND: u32 = CODE + 0x40;
    const OUT: Region = Region::new("out", 0x6100_0000, 0x10);
    const RET: u32 = 0x0000_8067;
    // `sw a1, offset(a2)` and `lw a1, 0(a0)`.
    let store_at_a2 = |offset: u32| (offset << 7) | (11 << 20) | (12 << 15) | (0b010 << 12) | 0x23;
    let load_a1 = (10 << 15) | (0b010 << 12) | (11 << 7) | 0x03;
    // The first keeps `a1` in RAM; the entry between overwrites it there;
    // the second reads it back and tells the block.
    let mut code: Vec<u32> = vec![store_at_a0(Reg::A1, 0), RET];
    code.resize(0x8, 0);
    code.extend([store_at_a0(Reg::A1, 0), RET]);
    code.resize(0x10, 0);
    code.extend([load_a1, store_at_a2(0), RET]);
    let bytes = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let memory = Memory::new(vec![
        Segment::new(CODE, Contents::Code(bytes)),
        Segment::stack(0x3000_0000, 0x100),
        Segment::new(DATA, Contents::Data(vec![0; 4])),
    ])
    .unwrap();
    let image = Image::of(memory, 0x3000_0100);
    let a2 = (Reg::constant::<12>(), 0x6100_0000);
    let first: (u32, &[(Reg, u32)]) = (CODE, &[(Reg::A0, DATA), (Reg::A1, 0x1234)]);

    let mut log = JournalLog::marked(AsWritten);
    log.block(OUT, 0);
    let between: &[(u32, &[(Reg, u32)])] = &[(BETWEEN, &[(Reg::A0, DATA), (Reg::A1, 0x5678)])];
    let (ran, second) = run_after(
        &image,
        first,
        between,
        (SECOND, |_: &Memory| vec![(Reg::A0, DATA), a2]),
        NOTHING,
        &log,
        &mut |_, _| {},
    );
    assert!(
        matches!(ran.ended, Ended::Returned { .. }),
        "{:?}",
        ran.ended
    );
    let second = second.expect("the first returned");
    assert!(
        matches!(second.run.ended, Ended::Returned { .. }),
        "{:?}",
        second.run.ended
    );
    // The second read what the entry between left, not the first's.
    assert_eq!(log.word(OUT, 0), Some(0x5678));
    assert_eq!(second.begins, 0);

    // An entry between that stops is the second; the second does not run.
    let mut stopped = JournalLog::marked(AsWritten);
    stopped.block(OUT, 0);
    let failing: &[(u32, &[(Reg, u32)])] = &[(BETWEEN, &[(Reg::A0, 0x7000_0000), (Reg::A1, 1)])];
    let (ran, second) = run_after(
        &image,
        first,
        failing,
        (SECOND, |_: &Memory| vec![(Reg::A0, DATA), a2]),
        NOTHING,
        &stopped,
        &mut |_, _| {},
    );
    assert!(
        matches!(ran.ended, Ended::Returned { .. }),
        "{:?}",
        ran.ended
    );
    let second = second.expect("the first returned");
    assert!(
        matches!(second.run.ended, Ended::Stopped { .. }),
        "{:?}",
        second.run.ended
    );
    assert_eq!(stopped.entries(), []);
}

#[test]
fn a_call_of_the_marked_function_is_marked_once_and_its_callee_s_transfers_are_not() {
    const PARENT: (u32, u32) = (0x4000_3000, 0x4000_3100);
    const CHILD: u32 = 0x4000_4000;
    const GRANDCHILD: u32 = 0x4000_5000;
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(
        &log,
        Calls {
            hold: Some(HOLD),
            answered: &[],
            marked: &[PARENT],
            span: None,
            paired: &[],
            overridden: &[],
        },
        &mut quiet,
    );
    let mut registers = Registers::new();
    // The parent calls its child: the link a return into the parent.
    registers.set(Reg::RA, PARENT.0 + 0x10);
    assert_eq!(bus.call(CHILD, &mut registers), Called::NotTaken);
    // The child's own jump keeps the link: no second mark.
    assert_eq!(bus.call(CHILD + 0x20, &mut registers), Called::NotTaken);
    // The child's call links a return into the child: not the parent's.
    registers.set(Reg::RA, CHILD + 0x24);
    assert_eq!(bus.call(GRANDCHILD, &mut registers), Called::NotTaken);
    // The grandchild returns into the child, the child into the parent.
    assert_eq!(bus.call(CHILD + 0x24, &mut registers), Called::NotTaken);
    registers.set(Reg::RA, PARENT.0 + 0x10);
    assert_eq!(bus.call(PARENT.0 + 0x10, &mut registers), Called::NotTaken);
    // The same call site again, after the return: a second call, marked.
    assert_eq!(bus.call(CHILD, &mut registers), Called::NotTaken);
    // A call outside the parent is not marked.
    registers.set(Reg::RA, CODE);
    assert_eq!(bus.call(GRANDCHILD, &mut registers), Called::NotTaken);
    assert_eq!(
        log.entries(),
        [
            Entry::Mark(Mark::Called(CHILD)),
            Entry::Mark(Mark::Called(CHILD))
        ]
    );
}

#[test]
fn the_calls_of_each_marked_function_are_marked_when_one_calls_another() {
    const OUTER: (u32, u32) = (0x4000_3000, 0x4000_3100);
    const INNER: (u32, u32) = (0x4000_3800, 0x4000_3900);
    const CHILD: u32 = 0x4000_4000;
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(
        &log,
        Calls {
            hold: Some(HOLD),
            answered: &[],
            marked: &[OUTER, INNER],
            span: None,
            paired: &[],
            overridden: &[],
        },
        &mut quiet,
    );
    let mut registers = Registers::new();
    // The outer function calls the inner one, which calls the child.
    registers.set(Reg::RA, OUTER.0 + 0x10);
    assert_eq!(bus.call(INNER.0, &mut registers), Called::NotTaken);
    registers.set(Reg::RA, INNER.0 + 0x8);
    assert_eq!(bus.call(CHILD, &mut registers), Called::NotTaken);
    // The child returns into the inner function, the inner into the outer.
    assert_eq!(bus.call(INNER.0 + 0x8, &mut registers), Called::NotTaken);
    registers.set(Reg::RA, OUTER.0 + 0x10);
    assert_eq!(bus.call(OUTER.0 + 0x10, &mut registers), Called::NotTaken);
    // The outer function calls the child itself.
    registers.set(Reg::RA, OUTER.0 + 0x20);
    assert_eq!(bus.call(CHILD, &mut registers), Called::NotTaken);
    assert_eq!(
        log.entries(),
        [
            Entry::Mark(Mark::Called(INNER.0)),
            Entry::Mark(Mark::Called(CHILD)),
            Entry::Mark(Mark::Called(CHILD))
        ]
    );
}

#[test]
fn a_call_of_the_span_s_function_begins_a_span_and_its_return_ends_it() {
    const SPAN: u32 = 0x4000_6000;
    const INNER: u32 = 0x4000_7000;
    const BACK: u32 = CODE + 0x40;
    let log = log();
    // The observer is told each edge after its mark, with the models.
    let mut told = Vec::new();
    let mut at_edge = |mark: Mark, _: &AsWritten| told.push((mark, log.entries().len()));
    let mut bus = JournalBus::new(
        &log,
        Calls {
            hold: None,
            answered: &[],
            marked: &[],
            span: Some(SPAN),
            paired: &[],
            overridden: &[],
        },
        &mut at_edge,
    );
    let mut registers = Registers::new();
    // The caller calls the span's function: the link its return.
    registers.set(Reg::RA, BACK);
    assert_eq!(bus.call(SPAN, &mut registers), Called::NotTaken);
    // Inside, a call and its return: neither ends the span.
    registers.set(Reg::RA, SPAN + 0x10);
    assert_eq!(bus.call(INNER, &mut registers), Called::NotTaken);
    assert_eq!(bus.call(SPAN + 0x10, &mut registers), Called::NotTaken);
    // The function returns to its caller: the span ends.
    assert_eq!(bus.call(BACK, &mut registers), Called::NotTaken);
    // A second call is a second span.
    registers.set(Reg::RA, BACK);
    assert_eq!(bus.call(SPAN, &mut registers), Called::NotTaken);
    assert_eq!(bus.call(BACK, &mut registers), Called::NotTaken);
    assert_eq!(
        log.entries(),
        [
            Entry::Mark(Mark::SpanBegan),
            Entry::Mark(Mark::SpanEnded),
            Entry::Mark(Mark::SpanBegan),
            Entry::Mark(Mark::SpanEnded),
        ]
    );
    assert_eq!(
        told,
        [
            (Mark::SpanBegan, 1),
            (Mark::SpanEnded, 2),
            (Mark::SpanBegan, 3),
            (Mark::SpanEnded, 4),
        ]
    );
}

#[test]
fn a_call_of_a_paired_function_is_marked_to_its_return() {
    const PAIRED: u32 = 0x4000_9000;
    const INNER: u32 = 0x4000_a000;
    const BACK: u32 = CODE + 0x40;
    let log = log();
    let mut at_edge = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(
        &log,
        Calls {
            hold: None,
            answered: &[],
            marked: &[],
            span: None,
            paired: &[PAIRED],
            overridden: &[],
        },
        &mut at_edge,
    );
    let mut registers = Registers::new();
    registers.set(Reg::RA, BACK);
    assert_eq!(bus.call(PAIRED, &mut registers), Called::NotTaken);
    // Inside, a call and its return end nothing.
    registers.set(Reg::RA, PAIRED + 0x10);
    assert_eq!(bus.call(INNER, &mut registers), Called::NotTaken);
    assert_eq!(bus.call(PAIRED + 0x10, &mut registers), Called::NotTaken);
    // The return to the caller ends the call; another function is none.
    assert_eq!(bus.call(BACK, &mut registers), Called::NotTaken);
    assert_eq!(bus.call(INNER, &mut registers), Called::NotTaken);
    assert_eq!(
        log.entries(),
        [
            Entry::Mark(Mark::PairedBegan(PAIRED)),
            Entry::Mark(Mark::PairedEnded(PAIRED)),
        ]
    );
}

#[test]
fn a_call_of_an_overridden_function_is_marked_and_runs_its_own_code() {
    const WEAK: u32 = 0x4000_8000;
    const OTHER: u32 = 0x4000_9000;
    let log = log();
    let mut quiet = |_: Mark, _: &AsWritten| {};
    let mut bus = JournalBus::new(
        &log,
        Calls {
            hold: None,
            answered: &[],
            marked: &[],
            span: None,
            paired: &[],
            overridden: &[(WEAK, "weak")],
        },
        &mut quiet,
    );
    let mut registers = Registers::new();
    registers.set(Reg::RA, CODE + 0x40);
    // A call of the weak function is marked and left to its code; a jump
    // inside it and a call of another function are not marked.
    assert_eq!(bus.call(WEAK, &mut registers), Called::NotTaken);
    assert_eq!(bus.call(WEAK + 0x8, &mut registers), Called::NotTaken);
    assert_eq!(bus.call(OTHER, &mut registers), Called::NotTaken);
    assert_eq!(bus.call(WEAK, &mut registers), Called::NotTaken);
    assert_eq!(
        log.entries(),
        [
            Entry::Mark(Mark::Overridden("weak")),
            Entry::Mark(Mark::Overridden("weak")),
        ]
    );
}
