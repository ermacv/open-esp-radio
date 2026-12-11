//! The bus's rules, through `Bus`, without the ROM.

use super::*;
use oer_tools_test_journal::{Access, AsWritten, Direction, Entry, Region};

const STATUS: Region = Region::new("status", 0x6000_0000, 0x10);
/// `ets_delay_us`'s address in these tests.
const DELAY: u32 = 0x4000_1000;
const CODE: u32 = 0x4000_0100;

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
    let mut bus = VendorBus::new(&log, Some(DELAY));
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
    let mut bus = VendorBus::new(&log, Some(DELAY));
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
fn a_repeat_moves_one_microsecond_and_is_marked_before_its_read() {
    let log = log();
    let mut bus = VendorBus::new(&log, Some(DELAY));
    assert_eq!(
        bus.load(0x6000_0008, Width::Word, CODE, Repeat::Changed),
        Loaded::Value(0x55)
    );
    assert_eq!(log.time().now(), 0, "a first read moves no time");
    assert_eq!(
        bus.load(0x6000_0008, Width::Word, CODE, Repeat::Unchanged),
        Loaded::Value(0x55)
    );
    assert_eq!(log.time().now(), 1);
    assert_eq!(log.entries(), [read(8), Entry::Mark(Mark::Repeat), read(8)]);
    // One address, one label, from the first entry.
    assert_eq!(bus.labels, [(0, CODE)]);
}

#[test]
fn a_delay_is_marked_moves_its_microseconds_and_is_taken() {
    let log = log();
    let mut bus = VendorBus::new(&log, Some(DELAY));
    let mut registers = Registers::new();
    registers.set(Reg::A0, 7);
    // A `jal` of four bytes at CODE + 2 links CODE + 6; the label is the
    // address two bytes before the link.
    registers.set(Reg::RA, CODE.wrapping_add(6));
    assert_eq!(bus.call(DELAY, &mut registers), Called::Taken);
    assert_eq!(log.time().now(), 7);
    assert_eq!(log.entries(), [Entry::Mark(Mark::Delay(7))]);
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
fn a_delay_whose_argument_is_unset_and_another_call_are_not_taken() {
    let log = log();
    let mut bus = VendorBus::new(&log, Some(DELAY));
    let mut registers = Registers::new();
    registers.set(Reg::RA, CODE);
    assert_eq!(bus.call(DELAY, &mut registers), Called::NotTaken);
    registers.set(Reg::A0, 7);
    assert_eq!(
        bus.call(DELAY.wrapping_add(4), &mut registers),
        Called::NotTaken
    );
    // A ROM without `ets_delay_us` takes no call.
    let mut without = VendorBus::new(&log, None);
    assert_eq!(without.call(DELAY, &mut registers), Called::NotTaken);
    assert_eq!(log.time().now(), 0);
    assert_eq!(log.entries(), []);
}

#[test]
fn a_byte_is_read_and_written_in_its_place_and_the_rest_of_its_word_is_kept() {
    let log = log();
    let mut bus = VendorBus::new(&log, Some(DELAY));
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
    let rom = Rom::of(memory, 0x3000_0100);
    let arguments = [
        (Reg::A0, 0x7000_0000),
        (Reg::A1, 0x7100_0000),
        (Reg::constant::<12>(), 0x7200_0000),
    ];
    let run = run(&rom, CODE, &arguments, &log());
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
