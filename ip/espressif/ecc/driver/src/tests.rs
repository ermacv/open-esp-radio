//! The engine over a journal of register accesses, the block answered by its
//! model (`oer-ip-espressif-ecc-model`) behind what its chip feeds it with: what each operation answers, beside the software engine,
//! what it leaves, and what stops it.

use core::{
    cell::{Cell, RefCell},
    pin::pin,
    task::{Context, Poll, Waker},
};

use embassy_futures::select::{Either, select};
use oer_ip_espressif_ecc_block::{
    Done, Right,
    registers::{Engine, Operands, Status as StatusWords, conf},
    split,
};
use oer_ip_espressif_ecc_model::{Ecc as Model, Ending, Pace};
use oer_portable_crypto_contracts_engine::curve::{
    Kind, MAP_LEN, Parity, Point, Request, Scalar, Step,
};
use oer_portable_machine_mmio::{Block, Shut, hook::Hooked};
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Read, Region, RunDuration, RunInstant, Unmarked, Write,
    offset,
    preempted::{Preempted, Preempts, every_moment},
};
use oer_portable_time_contracts_clock::{Clock, Timer};
use oer_portable_time_values::Instant;

use super::*;

/// What the accelerator's chip does to it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fed {
    Off,
    /// On, and held in its reset.
    Held,
    On,
}

/// The accelerator in a chip.
struct Chip {
    ecc: Model,
    fed: Cell<Fed>,
    /// How often it was reset.
    resets: Cell<usize>,
    /// The accelerator was reached while it was off or stood in reset.
    dark: Cell<bool>,
    /// A calculation started while the ECDSA block could take the accelerator, or a multiplication of
    /// a point without the constant-time mode.
    loose: Cell<bool>,
}

impl Chip {
    fn reached(&self) {
        if self.fed.get() != Fed::On {
            self.dark.set(true);
        }
    }
}

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = oer_ip_espressif_ecc_block::registers::SIZE;
}

/// The accelerator's region in the journal.
fn region() -> Region {
    Region::of::<Unit>()
}

/// The line that holds the accelerator in its reset.
struct Reset<'a>(&'a Log);

impl ResetLine<resets::Block> for Reset<'_> {
    fn assert(&self) {
        let chip = self.0.answers();
        assert_ne!(
            chip.fed.replace(Fed::Held),
            Fed::Off,
            "a reset with no clock"
        );
        self.0
            .lend(Unit, |block| chip.ecc.reset(block, now(self.0)));
        chip.resets.set(chip.resets.get() + 1);
    }

    fn release(&self) {
        self.0.answers().fed.set(Fed::On);
    }
}

/// What the accelerator runs on.
struct Wired<'a> {
    reset: Reset<'a>,
    rate: Hertz,
}

impl<'a> Supply for Wired<'a> {
    type Place = Hooked<'a, Door<'a>, Unit>;
    type Reset = Reset<'a>;
    type Clocked = ();
    type On = Running<'a>;
    const SLOWEST: Hertz = CRYSTAL;

    fn on(self) -> Running<'a> {
        self.reset.0.answers().fed.set(Fed::Held);
        self.reset.assert();
        self.reset.release();
        Running(self)
    }
}

/// The accelerator with its gate open.
struct Running<'a>(Wired<'a>);

impl<'a> Supplied for Running<'a> {
    type Reset = Reset<'a>;
    type Clocked = ();

    fn rate(&self) -> Hertz {
        self.0.rate
    }

    fn reset_line(&self) -> &Reset<'a> {
        &self.0.reset
    }

    fn clocked(&self) -> &() {
        &()
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.reset.0.answers().fed.set(Fed::Off);
    }
}

const REFERENCE: Hertz = Hertz::constant::<240_000_000>();
const CRYSTAL: Hertz = Hertz::constant::<40_000_000>();

impl Answers for Chip {
    fn facts(
        &self,
        _: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        Some(&oer_ip_espressif_testing_words::ECC)
    }

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        self.reached();
        {
            if write.offset == offset!(conf::OFFSET) && write.word & conf::START_MASK != 0 {
                let multiplies = (write.word & conf::WORK_MODE_MASK)
                    >> conf::WORK_MODE_MASK.trailing_zeros()
                    == WorkMode::PointMultiply.bits().get();
                let constant = write.word & conf::SECURITY_MODE_MASK != 0;
                if self.ecc.is_free() || (multiplies && !constant) {
                    self.loose.set(true);
                }
            }
        }
        self.ecc.written(block, write);
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        self.reached();
        self.ecc.read(block, read);
    }
}

type Log = JournalLog<Chip>;
/// The journal as the engine stands over it: behind each access the handler may come.
type Door<'a> = Preempted<'a, Chip, Unmarked, Executor<'a>>;

/// Whether the interrupt's handler runs when its line is raised.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Handler {
    Runs,
    Never,
}

/// The line of the handler.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Line {
    Open,
    Closed,
}

/// The right to the handler: the switch of its line, which lies in the interrupt controller.
struct Switch<'e, 'a> {
    executor: &'e Executor<'a>,
    door: &'e Door<'a>,
}

struct Opened<'e>(&'e Cell<Line>);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        self.0.set(Line::Closed);
    }
}

impl Right for Switch<'_, '_> {
    type Open<'l>
        = Opened<'l>
    where
        Self: 'l;

    fn open(&mut self) -> Opened<'_> {
        self.executor.line.set(Line::Open);
        // A cause that stands enters as the line opens.
        self.door.step();
        Opened(&self.executor.line)
    }
}

/// The executor of the engine's task, its time the journal's, and the
/// interrupt's handler.
struct Executor<'a> {
    log: &'a Log,
    done: RefCell<Done<Hooked<'a, Log, Unit>>>,
    handler: Cell<Handler>,
    line: Cell<Line>,
    told: Cell<bool>,
    /// How often the engine gave way.
    ways: Cell<usize>,
    /// The moment at which others take the hart, and for how long.
    taken: Cell<Option<(usize, RunDuration)>>,
}

fn now(log: &Log) -> RunInstant {
    log.time().now()
}

impl Executor<'_> {
    /// A microsecond passes; the handler runs if its line is raised.
    fn tick(&self) {
        self.log.time().advance(RunDuration::from_micros(1));
        self.enters();
    }

    /// The handler runs if its line is raised.
    fn enters(&self) {
        if self.handler.get() == Handler::Runs
            && self.line.get() == Line::Open
            && self.log.answers().ecc.raises(now(self.log))
        {
            self.done.borrow_mut().acknowledge();
            self.told.set(true);
        }
    }

    /// `future` to its end, a microsecond a poll.
    fn run<T>(&self, future: impl Future<Output = T>) -> T {
        let mut future = pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..300_000 {
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return value;
            }
            self.tick();
        }
        panic!("the engine ends within 300 ms");
    }
}

impl Preempts for Executor<'_> {
    fn comes(&self, moment: usize) {
        if let Some((_, length)) = self.taken.get().filter(|(at, _)| *at == moment) {
            self.log.time().advance(length);
        }
        self.enters();
    }
}

/// The executor as the engine waits with it.
#[derive(Clone, Copy)]
struct Lent<'e, 'a>(&'e Executor<'a>);

fn until(ready: impl Fn() -> bool) -> impl Future<Output = ()> {
    core::future::poll_fn(move |_| {
        if ready() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
}

impl Clock for Lent<'_, '_> {
    fn now(&self) -> Instant {
        self.0.log.now()
    }
}

impl Timer for Lent<'_, '_> {
    fn wait_until(&self, deadline: Instant) -> impl Future<Output = ()> {
        until(move || self.now() >= deadline)
    }
}

impl Waits for Lent<'_, '_> {
    fn forget(&mut self) {
        self.0.told.set(false);
    }

    async fn told(&mut self, limit: Duration) -> Result<(), Overdue> {
        match select(until(|| self.0.told.take()), self.wait_for(limit)).await {
            Either::First(()) => Ok(()),
            Either::Second(_) => Err(Overdue),
        }
    }

    fn give_way(&self) -> impl Future<Output = ()> {
        self.0.ways.set(self.0.ways.get() + 1);
        let polls = Cell::new(0);
        until(move || polls.replace(1) == 1)
    }
}

type Curve<'h, 's, 'a> =
    EccCurve<'h, Wired<'a>, Switch<'s, 'a>, Lent<'h, 'a>, &'h JournalLog<Chip>>;

/// `body` with what the engine is made of, from a clock of `rate`. The words
/// are ones where nothing was written. How many steps its engines made.
fn with(
    rate: Hertz,
    pace: Pace,
    body: impl for<'a> FnOnce(&Executor<'a>, &mut dyn FnMut(&mut dyn FnMut(&mut Curve<'_, '_, 'a>))),
) -> usize {
    let log = JournalLog::new(Chip {
        ecc: Model::new(region(), pace),
        fed: Cell::new(Fed::Off),
        resets: Cell::new(0),
        dark: Cell::new(false),
        loose: Cell::new(false),
    });
    log.fill(u32::MAX);
    let log = &log;
    // The handler's part, over the journal itself: nothing comes into the handler.
    let (_, done) = split(
        Shut::new(Engine::new(Block::hooked_at(log, Unit))),
        Shut::new(Operands::new(Block::hooked_at(log, Unit))),
        StatusWords::new(Block::hooked_at(log, Unit)),
    );
    let executor = Executor {
        log,
        done: RefCell::new(done),
        handler: Cell::new(Handler::Runs),
        line: Cell::new(Line::Closed),
        told: Cell::new(false),
        ways: Cell::new(0),
        taken: Cell::new(None),
    };
    let door = &Door::new(log, &executor);
    let (accelerator, _) = split(
        Shut::new(Engine::new(Block::hooked_at(door, Unit))),
        Shut::new(Operands::new(Block::hooked_at(door, Unit))),
        StatusWords::new(Block::hooked_at(door, Unit)),
    );
    let mut accelerator = accelerator.served(Switch {
        executor: &executor,
        door,
    });
    body(&executor, &mut |run| {
        let mut curve: Curve<'_, '_, '_> = EccCurve::new(
            &mut accelerator,
            Wired {
                reset: Reset(log),
                rate,
            },
            Lent(&executor),
            log,
        );
        run(&mut curve);
    });
    let chip = log.answers();
    assert!(!chip.dark.get(), "the block was reached while it was off");
    assert!(
        !chip.loose.get(),
        "a start without the hold or the constant time"
    );
    door.made()
}

/// `body` with the engine once.
fn on(
    rate: Hertz,
    pace: Pace,
    body: impl for<'a> Fn(&Executor<'a>, &mut Curve<'_, '_, 'a>),
) -> usize {
    with(rate, pace, |executor, engine| {
        engine(&mut |curve| body(executor, curve));
    })
}

/// Nothing runs, nothing is in the memories, and the interrupt is off, its line
/// closed.
fn is_erased(executor: &Executor<'_>) -> bool {
    let (chip, now) = (executor.log.answers(), now(executor.log));
    executor.line.get() == Line::Closed
        && !chip.ecc.runs(now)
        && !chip.ecc.raises(now)
        && Memory::ALL.iter().all(|memory| {
            let number = |block: &mut BlockWords<'_>| chip.ecc.number(block, *memory, now);
            executor.log.lend(Unit, number) == ZERO
        })
}

struct Asker;

/// What the engine answers to `step`, none when it stopped, and that it
/// leaves nothing.
fn ask<'s, S: Step<Lent<'s> = ()>>(
    executor: &Executor<'_>,
    curve: &mut Curve<'_, '_, '_>,
    step: &'s S,
) -> Option<<S::Kind as Kind>::Answer> {
    let running = curve.start(step.ask((), &Asker).into_operation());
    let answer = executor.run(running.ended()).answer(step).ok();
    assert!(is_erased(executor));
    answer
}

/// What the software engine answers to `step`.
fn software<'s, S: Step<Lent<'s> = ()>>(step: &'s S) -> <S::Kind as Kind>::Answer {
    oer_portable_crypto_software_curve::run(step.ask((), &Asker).into_operation())
        .answer(step)
        .unwrap_or_else(|_| panic!("software does not stop"))
}

macro_rules! steps {
    ($($name:ident($($field:ident: $type:ty),*) = $kind:ident, $request:ident;)*) => {$(
        struct $name { $($field: $type),* }

        impl Step for $name {
            type Kind = $kind;
            type Lent<'a> = ();

            fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, $kind> {
                Request::$request(by, $(&self.$field),*)
            }
        }
    )*};
}

steps! {
    Times(scalar: Scalar, point: Point) = Multiply, multiply;
    IsPoint(x: FieldElement, y: FieldElement) = Check, check;
    Plus(first: Point, second: Point) = Add, add;
    Mapped(value: [u8; MAP_LEN]) = Map, map;
    Of(x: [u8; LEN], y: Parity) = Decompress, decompress;
}

fn small(value: u8) -> [u8; LEN] {
    let mut octets = [0; LEN];
    octets[LEN - 1] = value;
    octets
}

/// A scalar with a bit in every word.
const LONG: [u8; LEN] = {
    let mut octets = [0; LEN];
    let mut at = 0;
    let mut octet = 1_u8;
    while at < LEN {
        octets[at] = octet;
        octet += 7;
        at += 1;
    }
    octets
};

fn times(scalar: [u8; LEN], point: Point) -> Times {
    Times {
        scalar: Scalar::new(&scalar).expect("a scalar"),
        point,
    }
}

fn octets(point: &Point) -> ([u8; LEN], [u8; LEN]) {
    (*point.x().octets(), *point.y().octets())
}

fn element(octets: &[u8; LEN]) -> FieldElement {
    FieldElement::new(octets).expect("below p")
}

/// The engine after `body` still answers.
fn answers(executor: &Executor<'_>, curve: &mut Curve<'_, '_, '_>) {
    let step = times(LONG, Point::GENERATOR);
    let answer = ask(executor, curve, &step).expect("it runs");
    assert_eq!(octets(&answer), octets(&software(&step)));
}

/// Either source, its clock as it is and at the highest level of its protection.
const PACES: [(Hertz, Pace); 4] = [
    (REFERENCE, Pace::REFERENCE_240),
    (CRYSTAL, Pace::CRYSTAL),
    (REFERENCE, Pace::REFERENCE_240_PROTECTED),
    (CRYSTAL, Pace::CRYSTAL_PROTECTED),
];

#[test]
fn every_operation_answers_as_the_software_does_at_every_pace() {
    for (rate, pace) in PACES {
        on(rate, pace, |executor, curve| {
            let g = || Point::GENERATOR;
            answers(executor, curve);
            let other = software(&times(LONG, g()));
            for (first, second) in [
                (g(), other.duplicate()),
                (other.duplicate(), other.duplicate()),
                (g(), g().negated()),
            ] {
                let step = Plus { first, second };
                let answer = ask(executor, curve, &step).expect("it runs");
                assert_eq!(
                    answer.as_ref().map(octets),
                    software(&step).as_ref().map(octets)
                );
            }
            for (x, y) in [(g(), g()), (g(), other.duplicate())] {
                let step = IsPoint {
                    x: element(x.x().octets()),
                    y: element(y.y().octets()),
                };
                let answer = ask(executor, curve, &step).expect("it runs");
                assert_eq!(
                    answer.as_ref().map(octets),
                    software(&step).as_ref().map(octets)
                );
            }
            for fill in [0, 1, 0x5a, 0xff] {
                let step = Mapped {
                    value: [fill; MAP_LEN],
                };
                let answer = ask(executor, curve, &step).expect("it runs");
                assert_eq!(octets(&answer), octets(&software(&step)));
            }
            // An x of either kind is among these, and one that is no number
            // of the field.
            let mut points = [0, 0];
            for x in (1..8).map(small).chain([[0xff; LEN]]) {
                let step = Of {
                    x,
                    y: Parity::of(&small(1)),
                };
                let answer = ask(executor, curve, &step).expect("it runs").point();
                assert_eq!(
                    answer.as_ref().map(octets),
                    software(&step).point().as_ref().map(octets)
                );
                points[usize::from(answer.is_some())] += 1;
            }
            assert!(points[0] > 1 && points[1] > 0);
            assert_eq!(curve.last_stop(), None);
        });
    }
}

#[test]
fn the_future_of_an_operation_holds_its_state_once() {
    on(REFERENCE, Pace::REFERENCE_240, |_, curve| {
        let map = Mapped {
            value: [3; MAP_LEN],
        };
        let running = curve.start(map.ask((), &Asker).into_operation());
        let state = size_of_val(&running);
        assert!(state > size_of::<Mapping>());
        let future = size_of_val(&running.ended());
        assert!(future < state + size_of::<Mapping>() / 2);
    });
}

#[test]
fn a_procedure_gives_way_after_each_turn_and_a_calculation_never() {
    on(REFERENCE, Pace::REFERENCE_240, |executor, curve| {
        answers(executor, curve);
        assert_eq!(executor.ways.replace(0), 0);
        let map = Mapped {
            value: [3; MAP_LEN],
        };
        ask(executor, curve, &map).expect("it runs");
        assert_eq!(executor.ways.replace(0), Mapping::TURNS - 1);
        let search = Of {
            x: small(5),
            y: Parity::of(&small(0)),
        };
        ask(executor, curve, &search).expect("it runs");
        assert_eq!(executor.ways.replace(0), Decompression::TURNS - 1);
    });
}

#[test]
fn an_operation_let_go_is_stopped_and_erased_and_the_next_is_right() {
    on(REFERENCE, Pace::REFERENCE_240, |executor, curve| {
        let product = times(LONG, Point::GENERATOR);
        let map = Mapped {
            value: [3; MAP_LEN],
        };
        for polls in [0, 1, 40, 7_000] {
            let mut cx = Context::from_waker(Waker::noop());
            let running = curve.start(product.ask((), &Asker).into_operation());
            assert!(!is_erased(executor));
            {
                let mut ended = pin!(running.ended());
                for _ in 0..polls {
                    assert!(ended.as_mut().poll(&mut cx).is_pending());
                    executor.tick();
                }
            }
            assert!(is_erased(executor));
            answers(executor, curve);
            {
                let running = curve.start(map.ask((), &Asker).into_operation());
                let mut ended = pin!(running.ended());
                for _ in 0..polls.min(20) {
                    assert!(ended.as_mut().poll(&mut cx).is_pending());
                }
            }
            assert!(is_erased(executor));
            answers(executor, curve);
        }
    });
}

#[test]
fn a_block_that_does_not_end_stops_the_operation_alone() {
    on(REFERENCE, Pace::REFERENCE_240, |executor, curve| {
        let ecc = &executor.log.answers().ecc;
        let map = Mapped {
            value: [3; MAP_LEN],
        };
        ecc.ends(Ending::Never);
        let start = executor.log.time().now();
        assert!(ask(executor, curve, &times(LONG, Point::GENERATOR)).is_none());
        let took = executor.log.time().now().saturating_duration_since(start);
        assert!((41_667..41_767).contains(&took.as_micros()));
        assert_eq!(
            curve.last_stop(),
            Some(EccStop::Overdue {
                work: WorkMode::PointMultiply,
                status: RawStatus::Clear,
            })
        );
        assert!(ask(executor, curve, &map).is_none());
        assert_eq!(curve.last_stop(), Some(EccStop::Unsettled));
        ecc.ends(Ending::InTime);
        answers(executor, curve);
    });
}

/// From either source: a calculation past its limit stops its operation, at the limit, and one
/// within it does not. The limits lie apart from the longest that was measured, which
/// [`every_operation_answers_as_the_software_does_at_every_pace`] runs.
#[test]
fn a_calculation_ends_its_operation_only_past_its_limit() {
    let paced = |product, modular| Pace {
        product: RunDuration::from_micros(product),
        modular: RunDuration::from_micros(modular),
        ..Pace::CRYSTAL_PROTECTED
    };
    for (rate, limit) in [(REFERENCE, 41_667), (CRYSTAL, 250_000)] {
        for (over, stops) in [(false, false), (true, true)] {
            let product = if over { limit + 10 } else { limit - 10 };
            let modular = if over { 110 } else { 95 };
            on(rate, paced(product, modular), |executor, curve| {
                let asked = ask(executor, curve, &times(LONG, Point::GENERATOR));
                assert_eq!(asked.is_none(), stops, "a product of {product} us");
                let start = executor.log.time().now();
                let map = Mapped {
                    value: [3; MAP_LEN],
                };
                assert_eq!(ask(executor, curve, &map).is_none(), stops);
                if stops {
                    // The first multiplication, its looks alone.
                    let took = executor
                        .log
                        .time()
                        .now()
                        .saturating_duration_since(start)
                        .as_micros();
                    assert!((100..130).contains(&took), "{took} us");
                    assert_eq!(curve.last_stop(), Some(EccStop::Unsettled));
                }
            });
        }
    }
}

#[test]
fn an_interrupt_that_does_not_run_is_told_apart_and_its_late_word_is_no_later_end() {
    on(REFERENCE, Pace::REFERENCE_240, |executor, curve| {
        executor.handler.set(Handler::Never);
        assert!(ask(executor, curve, &times(LONG, Point::GENERATOR)).is_none());
        assert_eq!(
            curve.last_stop(),
            Some(EccStop::Overdue {
                work: WorkMode::PointMultiply,
                status: RawStatus::Raised,
            })
        );
        executor.handler.set(Handler::Runs);
        // The word of an end nobody waited for.
        executor.told.set(true);
        answers(executor, curve);
    });
}

/// Others take the hart between any two steps of the engine, for longer than its calculation lasts: the end is told as
/// the line opens or behind whatever step stands then, and the operation answers. What an end told before, which
/// nobody waited for, tells nothing.
#[test]
fn an_end_between_any_two_steps_is_told() {
    let length = RunDuration::from_micros(20);
    let pace = Pace {
        product: RunDuration::from_micros(16),
        ..Pace::REFERENCE_240
    };
    let g = Point::GENERATOR;
    let check = IsPoint {
        x: element(g.x().octets()),
        y: element(g.y().octets()),
    };
    let product = times(LONG, Point::GENERATOR);
    let right = octets(&software(&product));
    let checks = every_moment(|moment| {
        on(REFERENCE, pace, |executor, curve| {
            executor.taken.set(Some((moment, length)));
            executor.told.set(true);
            let point = ask(executor, curve, &check).flatten();
            assert!(point.is_some(), "taken behind step {moment}");
        })
    })
    .expect("the engine makes steps, and ends");
    let products = every_moment(|moment| {
        on(REFERENCE, pace, |executor, curve| {
            executor.taken.set(Some((moment, length)));
            executor.told.set(true);
            let answer = ask(executor, curve, &product);
            assert_eq!(
                answer.as_ref().map(octets),
                Some(right),
                "taken behind step {moment}"
            );
        })
    })
    .expect("the engine makes steps, and ends");
    // A product loads its scalar and reads its point beside.
    assert!(products > checks);
}

#[test]
fn a_product_from_the_crystal_is_overdue_by_the_reference_s_limit() {
    on(REFERENCE, Pace::CRYSTAL, |executor, curve| {
        assert!(ask(executor, curve, &times(LONG, Point::GENERATOR)).is_none());
    });
}

#[test]
fn the_engine_goes_off_with_its_value_and_comes_on_again_as_the_first_time() {
    with(REFERENCE, Pace::REFERENCE_240, |executor, engine| {
        let chip = executor.log.answers();
        for _ in 0..2 {
            assert_eq!(chip.fed.get(), Fed::Off);
            executor
                .log
                .lend(Unit, |block| Model::fill(block, 0x5a5a_5a5a));
            engine(&mut |curve| {
                assert!(chip.fed.get() == Fed::On && is_erased(executor));
                answers(executor, curve);
                chip.resets.set(0);
            });
            assert!(chip.fed.get() == Fed::Off && is_erased(executor));
            assert_eq!(chip.resets.get(), 1, "it goes off from a reset");
        }
    });
}

/// More than twice the longest a product was measured to take, from either clock and at the
/// highest level of its protection.
#[test]
fn a_limit_is_the_longest_calculation_s_steps_at_the_clock_s_rate() {
    for (rate, micros, pace) in [
        (REFERENCE, 41_667, Pace::REFERENCE_240_PROTECTED),
        (CRYSTAL, 250_000, Pace::CRYSTAL_PROTECTED),
    ] {
        assert_eq!(limit(rate), Duration::from_micros(micros));
        assert!(micros > 2 * pace.product.as_micros());
    }
}
