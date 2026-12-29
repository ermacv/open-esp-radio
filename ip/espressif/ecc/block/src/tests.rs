//! The accelerator's atoms over the journal of their accesses and over host
//! memory: each one's stores, in their order, and what it reads.

use std::{cell::RefCell, vec, vec::Vec};

use oer_portable_machine_mmio::{Block, Host, ResetLine, hook::Hooked};
use oer_portable_machine_model::{Direction, JournalLog, OneBlock};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Index;

use super::{
    Calculation, Done, Ecc, Memory, ModBase, Number, Polled, Right, SecurityMode,
    VerificationResult, WorkMode,
    registers::{
        Engine, SIZE, Status,
        conf::{self, KeyLength},
        free::{self, Free},
        int_clr,
        int_ena::{self, CalcDoneIntEna},
        resets,
    },
    split,
};

/// The accelerator's words, each filled with `fill`.
fn words(fill: u32) -> Vec<u32> {
    vec![fill; SIZE / 4]
}

fn engine(words: &mut [u32]) -> Engine<Host<'_>> {
    Engine::host(words).expect("the words")
}

type Log = JournalLog<OneBlock>;

/// Where the handler's line and the block's reset show themselves among the
/// block's stores: past its last word, as neither lies in it.
const OUTSIDE: usize = SIZE;
const OPENED: u32 = 1;
const CLOSED: u32 = 2;
const HELD: u32 = 3;
const LET_GO: u32 = 4;

/// What a test's line and reset did, after how many stores of the block.
type Marks = RefCell<Vec<(usize, u32)>>;

/// The line of a test's handler and the block's reset. They lie outside the
/// block, so each leaves its mark among the stores made so far.
#[derive(Clone, Copy)]
struct Outside<'a> {
    log: &'a Log,
    marks: &'a Marks,
}

impl Outside<'_> {
    fn mark(&self, what: u32) {
        self.marks
            .borrow_mut()
            .push((written(self.log).len(), what));
    }
}

struct Opened<'a>(Outside<'a>);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.0.mark(CLOSED);
    }
}

impl<'a> Right for Outside<'a> {
    type Open<'l>
        = Opened<'a>
    where
        Self: 'l;

    fn open(&mut self) -> Opened<'a> {
        self.mark(OPENED);
        Opened(*self)
    }
}

impl ResetLine<resets::Block> for Outside<'_> {
    fn assert(&self) {
        self.mark(HELD);
    }
    fn release(&self) {
        self.mark(LET_GO);
    }
}

fn written(log: &Log) -> Vec<(Offset, u32)> {
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| (access.offset, access.value))
        .collect()
}

/// `body` with the block's two parts over one memory filled with `fill`; the
/// stores it makes, in their order. The split makes none.
fn stores(
    fill: u32,
    body: impl for<'a> FnOnce(Ecc<Hooked<'a, Log, Unit>>, Done<Hooked<'a, Log, Unit>>),
) -> Vec<(Offset, u32)> {
    steps(fill, |ecc, done, _outside| body(ecc, done))
}

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

/// The same with a line and a reset, each step of which stands at
/// [`OUTSIDE`] between the stores.
fn steps(
    fill: u32,
    body: impl for<'a> FnOnce(Ecc<Hooked<'a, Log, Unit>>, Done<Hooked<'a, Log, Unit>>, Outside<'a>),
) -> Vec<(Offset, u32)> {
    let log = JournalLog::new(OneBlock(&oer_ip_espressif_testing_words::ECC));
    log.fill(fill);
    let status = Status::new(Block::hooked_at(&log, Unit));
    let engine = Engine::new(Block::hooked_at(&log, Unit));
    let (ecc, done) = split(engine, status);
    let marks = Marks::default();
    body(
        ecc,
        done,
        Outside {
            log: &log,
            marks: &marks,
        },
    );
    let mut stores = written(&log);
    for (after, what) in marks.take().into_iter().rev() {
        stores.insert(after, (at(OUTSIDE), what));
    }
    stores
}

fn at(offset: usize) -> Offset {
    Offset::of_usize(offset).expect("an offset of the block")
}

/// A number whose words tell it and themselves apart.
fn number(of: u32) -> Number {
    core::array::from_fn(|index| of << 8 | u32::try_from(index).unwrap())
}

const CHECK: Calculation = Calculation {
    work: WorkMode::PointVerify,
    base: ModBase::Order,
    security: SecurityMode::Plain,
};
const PRODUCT: Calculation = Calculation {
    work: WorkMode::PointMultiply,
    base: ModBase::Prime,
    security: SecurityMode::ConstantTime,
};

/// The stores of a start: the configuration without it, then with it.
fn started(calculation: Calculation) -> [(Offset, u32); 2] {
    // The word of `calculation`, by the block's own store of it.
    let mut words = words(0);
    engine(&mut words).store_conf(calculation.word(super::Start::Idle));
    let word = words[conf::OFFSET / 4];
    let stored = engine(&mut words).read_conf();
    assert_eq!(stored.key_length(), KeyLength::P256);
    assert_eq!(stored.work_mode_variant(), Some(calculation.work));
    assert_eq!(stored.mod_base(), calculation.base);
    assert_eq!(stored.security_mode(), calculation.security);
    [
        (at(conf::OFFSET), word),
        (at(conf::OFFSET), word | conf::START_MASK),
    ]
}

const CLEARED: u32 = int_clr::CALC_DONE_INT_CLR_MASK;

/// The stores of an erasure.
fn erased() -> Vec<(Offset, u32)> {
    stores(0, |mut ecc, _done| ecc.erase())
}

#[test]
fn a_raising_calculation_opens_its_line_last_and_ends_in_the_reverse_order() {
    let steps = steps(0, |ecc, _done, outside| {
        let mut ecc = ecc.served(outside);
        let raising = ecc.raise(PRODUCT, &outside);
        drop(raising);
    });
    let [configured, begun] = started(PRODUCT);
    let mut expected = vec![
        (at(int_clr::OFFSET), CLEARED),
        (at(int_ena::OFFSET), int_ena::CALC_DONE_INT_ENA_MASK),
        configured,
        begun,
        (at(OUTSIDE), OPENED),
        (at(OUTSIDE), CLOSED),
        (at(int_ena::OFFSET), 0),
        (at(int_clr::OFFSET), CLEARED),
        (at(OUTSIDE), HELD),
        (at(OUTSIDE), LET_GO),
    ];
    expected.extend(erased());
    assert_eq!(steps, expected);
}

#[test]
fn a_block_gives_back_the_right_it_took_and_polls_with_it_or_without() {
    let steps = steps(0, |ecc, _done, outside| {
        let mut served = ecc.served(outside);
        assert!(!served.poll(CHECK).is_ended());
        let (mut ecc, right): (Ecc<_, Polled>, _) = served.unserved();
        assert!(!ecc.poll(CHECK).is_ended());
        drop(ecc.served(right).raise(CHECK, &outside));
    });
    let [configured, begun] = started(CHECK);
    let polled = [(at(int_clr::OFFSET), CLEARED), configured, begun];
    // No poll opens the line, and the right that came back opens it again.
    assert_eq!(steps[..3], polled);
    assert_eq!(steps[3..6], polled);
    assert_eq!(steps[10], (at(OUTSIDE), OPENED));
}

#[test]
fn a_polled_calculation_clears_the_status_and_enables_nothing() {
    let stores = stores(0, |mut ecc, _done| {
        let polled = ecc.poll(CHECK);
        assert!(!polled.is_ended());
    });
    let [configured, begun] = started(CHECK);
    assert_eq!(stores, [(at(int_clr::OFFSET), CLEARED), configured, begun]);
}

#[test]
fn a_start_takes_nothing_from_the_word_before_it() {
    // Every bit stands: a start by a read-modify-write would keep the clock's
    // forced gates, the block's own reset and another curve.
    let stores = stores(u32::MAX, |mut ecc, _done| {
        let _polled = ecc.poll(CHECK);
    });
    let mut words = words(0);
    for (offset, value) in stores {
        if offset == at(conf::OFFSET) {
            words[conf::OFFSET / 4] = value;
            assert_eq!(value & conf::RESET_MASK, 0);
            let conf = engine(&mut words).read_conf();
            assert_eq!(conf.work_mode_variant(), Some(CHECK.work));
            assert_eq!(conf.key_length(), KeyLength::P256);
            assert_eq!(conf.security_mode(), SecurityMode::Plain);
        }
    }
}

#[test]
fn the_handler_clears_the_status_and_nothing_else() {
    assert_eq!(
        stores(u32::MAX, |_ecc, mut done| done.acknowledge()),
        [(at(int_clr::OFFSET), CLEARED)]
    );
}

#[test]
fn an_end_is_the_raw_status() {
    let mut ended = false;
    stores(u32::MAX, |mut ecc, _done| {
        ended = ecc.poll(CHECK).is_ended();
    });
    assert!(ended);
}

#[test]
fn each_memory_keeps_its_own_number() {
    stores(0, |mut ecc, _done| {
        for (of, memory) in (1..).zip(Memory::ALL) {
            ecc.load(memory, &number(of));
        }
        for (of, memory) in (1..).zip(Memory::ALL) {
            let mut read = Number::default();
            ecc.read(memory, &mut read);
            assert_eq!(read, number(of), "{memory:?}");
        }
    });
}

#[test]
fn an_erasure_leaves_no_word_of_any_memory() {
    let mut words = words(u32::MAX);
    let mut status = self::words(0);
    let status = Status::host(&mut status).expect("the words");
    split(engine(&mut words), status).0.erase();
    let engine = engine(&mut words);
    for index in Index::every() {
        for word in [
            engine.read_k(index).data(),
            engine.read_px(index).data(),
            engine.read_py(index).data(),
            engine.read_qx(index).data(),
            engine.read_qy(index).data(),
            engine.read_qz(index).data(),
        ] {
            assert_eq!(word, 0);
        }
    }
}

#[test]
fn the_hold_is_its_bit_alone() {
    assert_eq!(
        stores(u32::MAX, |mut ecc, _done| ecc.hold()),
        [(at(free::OFFSET), !free::FREE_MASK)]
    );
    assert_eq!(Free::Held.bits().get(), 0);
    assert_eq!(CalcDoneIntEna::Disabled.bits().get(), 0);
}

#[test]
fn the_verdict_is_what_the_hardware_shows() {
    for (fill, verdict) in [
        (u32::MAX, VerificationResult::OnCurve),
        (0, VerificationResult::OffCurve),
    ] {
        stores(fill, |ecc, _done| {
            assert_eq!(ecc.verdict(), verdict);
        });
    }
}
