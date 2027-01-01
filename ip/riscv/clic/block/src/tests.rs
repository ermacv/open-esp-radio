//! The controller's operations on the journal, on each of two harts: each against the accesses that it should make,
//! written out through the registers' accessors on a second journal, over zeros and over ones.

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Answers, BlockWords, JournalLog, Read, Write, compare_runs};

use super::{
    registers::{SIZE, attr::Shv, attr::Trig},
    *,
};

/// The bytes as they were written, and no device behind them.
struct Written;
impl Answers for Written {
    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}
    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
}

type Log = JournalLog<Written>;

/// The tests' instance of the block.
struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

type Place<'l> = Hooked<'l, Log, Unit>;

/// The four parts of hart `H`'s controller over `log`.
struct Whole<'l, const H: u8> {
    lines: Lines<H, Place<'l>>,
    config: Config<H, Place<'l>>,
    pending: Pending<H, Place<'l>>,
    enables: Enables<H, Place<'l>>,
}

impl<'l, const H: u8> Whole<'l, H> {
    fn of(log: &'l Log) -> Self {
        Self {
            lines: Lines::new(Block::hooked_at(log, Unit)),
            config: Config::new(Block::hooked_at(log, Unit)),
            pending: Pending::new(Block::hooked_at(log, Unit)),
            enables: Enables::new(Block::hooked_at(log, Unit)),
        }
    }

    /// The attribute byte, then the level byte.
    fn wired(&mut self, trigger: Trig, control: Control) {
        self.lines.modify_attr(LINE, |byte| {
            byte.set_shv(Shv::Vectored).set_trig(trigger);
        });
        self.lines.modify_ctl(LINE, |byte| {
            byte.set_ctl(control.byte());
        });
    }
}

const LINE: Index<LINES> = Index::constant::<34>();
const BITS: LevelBits = LevelBits::constant::<3>();
const LEVEL: Control = Control::level::<3, 3>();

/// `operation` of hart `H`'s controller makes the accesses of `expected`, over zeros and over ones.
fn same<const H: u8>(
    operation: impl Fn(&mut Clic<H, Place<'_>>, Bytes<'_, H, Place<'_>>),
    expected: impl Fn(&mut Whole<'_, H>, &OnHart<H>),
) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            || Written,
            |log| {
                log.fill(fill);
                let Whole {
                    lines,
                    config: _,
                    pending,
                    enables,
                } = Whole::<H>::of(log);
                let mut clic = Parts::new(lines, None).on(OnHart::host(), BITS);
                operation(&mut clic, Bytes::new(&pending, &enables));
            },
            |log| {
                log.fill(fill);
                expected(&mut Whole::of(log), &OnHart::host());
            },
        );
        assert_eq!(difference, None, "hart {H} over {fill:#x}");
    }
}

/// A wiring opens nothing and touches no pending byte; a task's clears it behind the edge; a line that nobody serves
/// is closed before its trigger and its level change.
fn a_line_is_written_in_its_order<const H: u8>() {
    same::<H>(
        |clic, _| clic.wire(LINE, LEVEL),
        |whole, _| whole.wired(Trig::PositiveLevel, LEVEL),
    );
    same::<H>(
        |clic, bytes| clic.wire_task(LINE, LEVEL, bytes),
        |whole, hart| {
            whole.wired(Trig::PositiveEdge, LEVEL);
            whole.pending.clear_line(LINE, hart);
        },
    );
    same::<H>(
        |clic, bytes| clic.vacate(LINE, LEVEL, bytes),
        |whole, hart| {
            whole.enables.disable_line(LINE, hart);
            whole.wired(Trig::PositiveLevel, LEVEL);
        },
    );
}

#[test]
fn a_line_of_either_hart_is_written_in_its_order() {
    a_line_is_written_in_its_order::<0>();
    a_line_is_written_in_its_order::<1>();
}

/// The level bits are set as the controller is made, where they are its to set, and the configuration's other fields
/// stay; without them it writes nothing.
fn level_bits_are_set_once<const H: u8>() {
    let log = Log::new(Written);
    log.fill(u32::MAX);
    let whole = Whole::<H>::of(&log);
    drop(Parts::new(whole.lines, None).on(OnHart::host(), BITS));
    assert!(log.accesses().is_empty());

    let Whole { lines, config, .. } = Whole::<H>::of(&log);
    drop(Parts::new(lines, Some(config)).on(OnHart::host(), BITS));
    let config = Whole::<H>::of(&log).config.read_int_config();
    assert_eq!(config.mnlbits().get(), 3);
    assert!(config.nvbits());
    assert_eq!(config.nmbits().get(), 3);
}

#[test]
fn either_hart_sets_its_level_bits_as_its_controller_is_made() {
    level_bits_are_set_once::<0>();
    level_bits_are_set_once::<1>();
}

/// An enable byte opens and closes its own line, a whole byte a store, and reads nothing.
#[test]
fn an_enable_byte_stores_its_own_line_s_and_reads_none() {
    let log = Log::new(Written);
    log.fill(0xa4a4_a4a4);
    let whole = Whole::<1>::of(&log);
    let hart = OnHart::<1>::host();
    let byte = Bytes::new(&whole.pending, &whole.enables).enable(LINE);
    for (store, open) in [
        (EnableByte::open as fn(&_, &_), true),
        (EnableByte::close, false),
    ] {
        let before = log.accesses().len();
        store(&byte, &hart);
        assert_eq!(log.accesses().len(), before + 1, "one store");
        assert_eq!(whole.lines.read_ie(LINE).ie(), open);
    }
}
