//! The accelerator's atoms over the journal of their accesses and over host
//! memory: each one's stores, in their order, and what it reads.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::{Block, Host, ResetLine, Shut, hook::Hooked};
use oer_portable_machine_model::{JournalLog, OneBlock, compare_runs};
use oer_portable_values_bounded::Index;

use super::{
    Calculation, Done, Ecc, Memory, ModBase, Number, Polled, Right, SecurityMode,
    VerificationResult, WorkMode,
    registers::{
        Engine, Operands, SIZE, Status,
        conf::{self, ClkEn, KeyLength, MemClockGateForceOn, Reset, Start},
        free::Free,
        int_ena::CalcDoneIntEna,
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

type Log = JournalLog<OneBlock, Outer>;
type Placed<'l> = Hooked<'l, Log, Unit>;

/// What the handler's line and the block's reset did: they lie outside the block, so each leaves a mark among its
/// accesses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outer {
    Opened,
    Closed,
    Held,
    LetGo,
}

/// The line of a test's handler and the block's reset.
#[derive(Clone, Copy)]
struct Outside<'a>(&'a Log);

struct Opened<'a>(Outside<'a>);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.0.0.mark(Outer::Closed);
    }
}

impl<'a> Right for Outside<'a> {
    type Open<'l>
        = Opened<'a>
    where
        Self: 'l;

    fn open(&mut self) -> Opened<'a> {
        self.0.mark(Outer::Opened);
        Opened(*self)
    }
}

impl ResetLine<resets::Block> for Outside<'_> {
    fn assert(&self) {
        self.0.mark(Outer::Held);
    }
    fn release(&self) {
        self.0.mark(Outer::LetGo);
    }
}

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

/// The accelerator over the places of `log`.
fn placed(log: &Log) -> (Ecc<Placed<'_>>, Done<Placed<'_>>) {
    let (engine, status) = parts(log);
    let operands = Operands::new(Block::hooked_at(log, Unit));
    split(Shut::new(engine), Shut::new(operands), status)
}

fn parts(log: &Log) -> (Engine<Placed<'_>>, Status<Placed<'_>>) {
    (
        Engine::new(Block::hooked_at(log, Unit)),
        Status::new(Block::hooked_at(log, Unit)),
    )
}

/// `body` with the block's two parts over one memory filled with `fill`.
fn over(fill: u32, body: impl for<'a> FnOnce(Ecc<Placed<'a>>, Done<Placed<'a>>)) {
    let log = Log::marked(OneBlock(&oer_ip_espressif_testing_words::ECC));
    log.fill(fill);
    let (ecc, done) = placed(&log);
    body(ecc, done);
}

/// `operation` makes the accesses of `expected`, the line's and the reset's steps among them, over zeros and
/// over ones. The split makes none.
fn same(
    operation: impl for<'a> Fn(Ecc<Placed<'a>>, Done<Placed<'a>>, Outside<'a>),
    expected: impl for<'a> Fn(&mut Engine<Placed<'a>>, &Status<Placed<'a>>, &'a Log),
) {
    for fill in [0, u32::MAX] {
        let parted = compare_runs(
            || OneBlock(&oer_ip_espressif_testing_words::ECC),
            |log| {
                log.fill(fill);
                let (ecc, done) = placed(log);
                operation(ecc, done, Outside(log));
            },
            |log| {
                log.fill(fill);
                let (mut engine, status) = parts(log);
                expected(&mut engine, &status, log);
            },
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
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

/// A start behind the status' clear: the configuration without it, then with it, each whole and of no word that
/// stood there, so nothing keeps the clock's forced gates, the block's own reset or another curve.
fn started(engine: &mut Engine<Placed<'_>>, status: &Status<Placed<'_>>, calculation: Calculation) {
    status.trigger_int_clr_calc_done_int_clr();
    configured(engine, calculation);
}

fn configured(engine: &mut Engine<Placed<'_>>, calculation: Calculation) {
    for start in [Start::Idle, Start::Start] {
        engine.store_conf(conf::Whole {
            start,
            reset: Reset::None,
            key_length: KeyLength::P256,
            mod_base: calculation.base,
            work_mode: calculation.work,
            security_mode: calculation.security,
            clk_en: ClkEn::Gated,
            mem_clock_gate_force_on: MemClockGateForceOn::Gated,
        });
    }
}

fn enable(engine: &mut Engine<Placed<'_>>, enable: CalcDoneIntEna) {
    engine.modify_int_ena(|word| {
        word.set_calc_done_int_ena(enable);
    });
}

/// A calculation whose end is raised, from its start to its guard's end.
fn raised(
    engine: &mut Engine<Placed<'_>>,
    status: &Status<Placed<'_>>,
    log: &Log,
    calculation: Calculation,
) {
    status.trigger_int_clr_calc_done_int_clr();
    enable(engine, CalcDoneIntEna::Enabled);
    configured(engine, calculation);
    log.mark(Outer::Opened);
    log.mark(Outer::Closed);
    enable(engine, CalcDoneIntEna::Disabled);
    status.trigger_int_clr_calc_done_int_clr();
    log.mark(Outer::Held);
    log.mark(Outer::LetGo);
    // Every word of every memory: `an_erasure_leaves_no_word_of_any_memory`.
    placed(log).0.clocked(&()).erase();
}

#[test]
fn a_raising_calculation_opens_its_line_last_and_ends_in_the_reverse_order() {
    same(
        |ecc, _done, outside| {
            let mut ecc = ecc.served(outside);
            let raising = ecc.clocked(&()).raise(PRODUCT, &outside);
            drop(raising);
        },
        |engine, status, log| raised(engine, status, log, PRODUCT),
    );
}

/// No poll opens the line, and the right that came back opens it again.
#[test]
fn a_block_gives_back_the_right_it_took_and_polls_with_it_or_without() {
    same(
        |ecc, _done, outside| {
            let mut served = ecc.served(outside);
            served.clocked(&()).poll(CHECK).is_ended();
            let (mut ecc, right): (Ecc<_, Polled>, _) = served.unserved();
            ecc.clocked(&()).poll(CHECK).is_ended();
            drop(ecc.served(right).clocked(&()).raise(CHECK, &outside));
        },
        |engine, status, log| {
            for _ in 0..2 {
                started(engine, status, CHECK);
                status.read_int_raw();
            }
            raised(engine, status, log, CHECK);
        },
    );
}

#[test]
fn a_polled_calculation_clears_the_status_and_enables_nothing() {
    same(
        |mut ecc, _done, _| {
            ecc.clocked(&()).poll(CHECK).is_ended();
        },
        |engine, status, _| {
            started(engine, status, CHECK);
            status.read_int_raw();
        },
    );
    over(0, |mut ecc, _done| {
        assert!(!ecc.clocked(&()).poll(CHECK).is_ended())
    });
}

#[test]
fn the_handler_clears_the_status_and_nothing_else() {
    same(
        |_ecc, mut done, _| done.acknowledge(),
        |_, status, _| status.trigger_int_clr_calc_done_int_clr(),
    );
}

#[test]
fn an_end_is_the_raw_status() {
    let mut ended = false;
    over(u32::MAX, |mut ecc, _done| {
        ended = ecc.clocked(&()).poll(CHECK).is_ended();
    });
    assert!(ended);
}

#[test]
fn each_memory_keeps_its_own_number() {
    over(0, |mut ecc, _done| {
        let mut ecc = ecc.clocked(&());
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
    let (mut controls, mut memories, mut status) = (words(0), words(u32::MAX), words(0));
    let status = Status::host(&mut status).expect("the words");
    let operands = Operands::host(&mut memories).expect("the words");
    split(
        Shut::new(engine(&mut controls)),
        Shut::new(operands),
        status,
    )
    .0
    .clocked(&())
    .erase();
    let operands = Operands::host(&mut memories).expect("the words");
    for index in Index::every() {
        for word in [
            operands.read_k(index).data(),
            operands.read_px(index).data(),
            operands.read_py(index).data(),
            operands.read_qx(index).data(),
            operands.read_qy(index).data(),
            operands.read_qz(index).data(),
        ] {
            assert_eq!(word, 0);
        }
    }
}

#[test]
fn the_hold_is_its_bit_alone() {
    same(
        |mut ecc, _done, _| ecc.clocked(&()).hold(),
        |engine, _, _| {
            engine.modify_free(|word| {
                word.set_free(Free::Held);
            });
        },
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
        over(fill, |mut ecc, _done| {
            assert_eq!(ecc.clocked(&()).verdict(), verdict);
        });
    }
}
