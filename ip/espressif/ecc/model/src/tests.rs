//! The model against known answers and the block's own atoms over it.

use oer_ip_espressif_ecc_block::{
    Calculation, Clocked, Done, Ecc as Accelerator, Memory, ModBase, Number, Right, SecurityMode,
    VerificationResult, WorkMode,
    registers::{Engine, Operands, SIZE, Status, resets},
    split,
};
use oer_portable_machine_mmio::{Block, ResetLine, Shut, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Region, RunDuration, RunInstant};

use super::{Ecc, Ending, NO_ANSWER, Pace, arithmetic::ZERO};

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

const REGION: Region = Region::of::<Unit>();

type Log = JournalLog<Ecc>;

/// The generator and its double.
///
/// SOURCE: NIST SP 800-186, 3.2.1.3 (P-256: G); 2 G is the first of the
/// multiples NIST publishes for P-256 ("Mathematical routines for the NIST
/// prime elliptic curves", 2010, 4.3).
const G: (Number, Number) = (
    [
        0xd898_c296,
        0xf4a1_3945,
        0x2deb_33a0,
        0x7703_7d81,
        0x63a4_40f2,
        0xf8bc_e6e5,
        0xe12c_4247,
        0x6b17_d1f2,
    ],
    [
        0x37bf_51f5,
        0xcbb6_4068,
        0x6b31_5ece,
        0x2bce_3357,
        0x7c0f_9e16,
        0x8ee7_eb4a,
        0xfe1a_7f9b,
        0x4fe3_42e2,
    ],
);
const TWICE: (Number, Number) = (
    [
        0x4766_9978,
        0xa60b_48fc,
        0x77f2_1b35,
        0xc089_69e2,
        0x04b5_1ac3,
        0x8a52_3803,
        0x8d03_4f7e,
        0x7cf2_7b18,
    ],
    [
        0x2278_73d1,
        0x9e04_b79d,
        0x3ce9_8229,
        0xba7d_ade6,
        0x9f74_30db,
        0x293d_9ac6,
        0xdb8e_d040,
        0x0777_5510,
    ],
);

const ONE: Number = [1, 0, 0, 0, 0, 0, 0, 0];
const TWO: Number = [2, 0, 0, 0, 0, 0, 0, 0];

fn calculation(work: WorkMode) -> Calculation {
    Calculation {
        work,
        base: ModBase::Prime,
        security: SecurityMode::ConstantTime,
    }
}

/// The right to the handler, whom a test calls itself: its line is nobody's.
struct Handler;

impl Right for Handler {
    type Open<'l> = ();

    fn open(&mut self) {}
}

/// The block's reset, which the model has beside its words.
struct Reset<'a>(&'a Log);

impl ResetLine<resets::Block> for Reset<'_> {
    fn assert(&self) {
        self.0
            .lend(Unit, |block| self.0.answers().reset(block, now(self.0)));
    }
    fn release(&self) {}
}

/// `body` with the block's parts over the model, which the journal holds.
fn with<R>(
    log: &mut Log,
    body: impl for<'a> FnOnce(
        &'a Log,
        Accelerator<Hooked<'a, Log, Unit>, Handler>,
        Done<Hooked<'a, Log, Unit>>,
    ) -> R,
) -> R {
    let log = &*log;
    let status = Status::new(Block::hooked_at(log, Unit));
    let engine = Shut::new(Engine::new(Block::hooked_at(log, Unit)));
    let operands = Shut::new(Operands::new(Block::hooked_at(log, Unit)));
    let (accelerator, done) = split(engine, operands, status);
    body(log, accelerator.served(Handler), done)
}

fn log(pace: Pace) -> Log {
    JournalLog::new(Ecc::new(REGION, pace))
}

/// Lets the hardware run for `micros`.
fn pass(log: &Log, micros: u64) {
    log.time().advance(RunDuration::from_micros(micros));
}

fn now(log: &Log) -> RunInstant {
    log.time().now()
}

/// The scalar as the hardware holds it.
fn scalar(log: &Log) -> Number {
    log.lend(Unit, |block| {
        log.answers().number(block, Memory::K, now(log))
    })
}

/// The answer in `Px` and `Py`.
fn answer<P: oer_portable_machine_mmio::Placement>(
    accelerator: &Clocked<'_, P, Handler>,
) -> (Number, Number) {
    let (mut x, mut y) = (ZERO, ZERO);
    accelerator.read(Memory::Px, &mut x);
    accelerator.read(Memory::Py, &mut y);
    (x, y)
}

#[test]
fn a_product_ends_in_its_time_with_the_interrupt_and_the_handler_clears_it() {
    let mut log = log(Pace::REFERENCE_240);
    with(&mut log, |log, mut block, mut done| {
        let mut accelerator = block.clocked(&());
        accelerator.load(Memory::K, &TWO);
        accelerator.load(Memory::Px, &G.0);
        accelerator.load(Memory::Py, &G.1);
        let reset = Reset(log);
        let running = accelerator.raise(calculation(WorkMode::PointMultiply), &reset);
        pass(log, 7_443);
        assert!(!log.answers().raises(now(log)));
        pass(log, 1);
        assert!(log.answers().raises(now(log)));
        done.acknowledge();
        assert!(!log.answers().raises(now(log)));
        let (mut x, mut y) = (ZERO, ZERO);
        running.read(Memory::Px, &mut x);
        running.read(Memory::Py, &mut y);
        assert_eq!((x, y), TWICE);
    });
}

#[test]
fn a_polled_calculation_raises_nothing_and_is_seen_by_its_raw_status() {
    let mut log = log(Pace::REFERENCE_240);
    with(&mut log, |log, mut block, _done| {
        let mut accelerator = block.clocked(&());
        for _ in 0..2 {
            // The second start clears what the first one left.
            accelerator.load(Memory::Px, &TWO);
            accelerator.load(Memory::Py, &TWO);
            let polled = accelerator.poll(calculation(WorkMode::ModMultiply));
            assert!(!polled.is_ended());
            pass(log, 4);
            assert!(polled.is_ended() && !log.answers().raises(now(log)));
            let mut product = ZERO;
            accelerator.read(Memory::Py, &mut product);
            assert_eq!(product, [4, 0, 0, 0, 0, 0, 0, 0]);
        }
    });
}

#[test]
fn a_sum_takes_a_jacobian_point_and_shows_infinity_as_zeros() {
    let mut log = log(Pace::REFERENCE_240);
    with(&mut log, |log, mut block, _done| {
        let mut accelerator = block.clocked(&());
        // The generator's opposite: p - y.
        let opposite = [
            0xc840_ae0a,
            0x3449_bf97,
            0x94ce_a131,
            0xd431_cca9,
            0x83f0_61e9,
            0x7118_14b5,
            0x01e5_8065,
            0xb01c_bd1c,
        ];
        for (y, z, sum) in [
            (G.1, ONE, TWICE),
            (opposite, ONE, (ZERO, ZERO)),
            (G.1, ZERO, G),
        ] {
            for (memory, number) in [
                (Memory::Px, &G.0),
                (Memory::Py, &G.1),
                (Memory::Qx, &G.0),
                (Memory::Qy, &y),
                (Memory::Qz, &z),
            ] {
                accelerator.load(memory, number);
            }
            let polled = accelerator.poll(calculation(WorkMode::PointAdd));
            pass(log, 554);
            assert!(polled.is_ended());
            assert_eq!(answer(&accelerator), sum);
        }
    });
}

#[test]
fn a_check_tells_the_curve_and_a_product_off_it_has_no_answer() {
    let mut log = log(Pace::REFERENCE_240);
    with(&mut log, |log, mut block, _done| {
        let mut accelerator = block.clocked(&());
        for (y, verdict) in [
            (G.1, VerificationResult::OnCurve),
            (G.0, VerificationResult::OffCurve),
        ] {
            accelerator.load(Memory::Px, &G.0);
            accelerator.load(Memory::Py, &y);
            let _polled = accelerator.poll(calculation(WorkMode::PointVerify));
            pass(log, 16);
            assert_eq!(accelerator.verdict(), verdict);
        }
        accelerator.load(Memory::K, &TWO);
        let _polled = accelerator.poll(calculation(WorkMode::PointMultiply));
        pass(log, 7_444);
        assert_eq!(answer(&accelerator).0, [NO_ANSWER; 8]);
    });
}

#[test]
fn the_reset_ends_a_product_with_no_status_and_leaves_the_scalar() {
    let mut log = log(Pace::REFERENCE_240);
    with(&mut log, |log, mut block, _done| {
        let mut accelerator = block.clocked(&());
        accelerator.load(Memory::K, &TWO);
        accelerator.load(Memory::Px, &G.0);
        accelerator.load(Memory::Py, &G.1);
        let reset = Reset(log);
        let running = accelerator.raise(calculation(WorkMode::PointMultiply), &reset);
        pass(log, 100);
        Reset(log).assert();
        pass(log, 10_000);
        assert!(!log.answers().raises(now(log)) && !log.answers().runs(now(log)));
        assert_eq!(scalar(log), TWO);
        // The guard erases what the reset leaves, and the next one is as the first.
        drop(running);
        assert_eq!(scalar(log), ZERO);
        let mut accelerator = block.clocked(&());
        accelerator.load(Memory::K, &TWO);
        accelerator.load(Memory::Px, &G.0);
        accelerator.load(Memory::Py, &G.1);
        let _polled = accelerator.poll(calculation(WorkMode::PointMultiply));
        pass(log, 7_444);
        assert_eq!(answer(&accelerator), TWICE);
        accelerator.erase();
        assert_eq!(scalar(log), ZERO);
    });
}

#[test]
fn a_start_over_a_running_calculation_spoils_it_and_one_that_never_ends_does_not() {
    let mut log = log(Pace::CRYSTAL);
    with(&mut log, |log, mut block, _done| {
        let mut accelerator = block.clocked(&());
        accelerator.load(Memory::K, &TWO);
        accelerator.load(Memory::Px, &G.0);
        accelerator.load(Memory::Py, &G.1);
        let _over = accelerator.poll(calculation(WorkMode::PointMultiply));
        let _polled = accelerator.poll(calculation(WorkMode::PointMultiply));
        pass(log, 44_663);
        assert_eq!(answer(&accelerator).0, [NO_ANSWER; 8]);
        log.answers().ends(Ending::Never);
        let polled = accelerator.poll(calculation(WorkMode::PointMultiply));
        pass(log, 1_000_000);
        assert!(!polled.is_ended() && log.answers().runs(now(log)));
    });
}
