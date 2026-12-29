//! The sensor over the journal of its words and a chip that says what is asked of it: what each
//! operation writes, in what order, and when the sensor is waited for. The timer is the
//! journal's, whose waits end at once with the time at their instant.

use core::{
    cell::RefCell,
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};
use std::vec::Vec;

use oer_ip_espressif_tsens_block::registers::{Control, SIZE, clk_conf, ctrl};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Answers, BlockWords, JournalLog, Read, Write};
use oer_portable_time_values::Duration;

use super::*;

/// What reached the sensor or its chip.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// The analog side's reset held; its settle; its power and its reset released.
    SideHeld,
    Settle,
    SideOn,
    SideOff,
    ClockOpen,
    ClockClosed,
    Reset,
    /// A store of the readout's word, by the bits that it set.
    Readout(u32),
    Power(PowerUp),
}

/// The sensor's chip: the steps, in their order, and the readout's word before the last store.
#[derive(Default)]
struct Chip {
    steps: RefCell<Vec<Step>>,
    readout: core::cell::Cell<u32>,
}

impl Chip {
    fn step(&self, step: Step) {
        self.steps.borrow_mut().push(step);
    }

    fn take_steps(&self) -> Vec<Step> {
        self.steps.take()
    }
}

impl Answers for Chip {
    fn facts(
        &self,
        _: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        Some(&oer_ip_espressif_testing_words::TSENS)
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        match usize::try_from(write.offset.get()).unwrap() {
            clk_conf::OFFSET => {
                let was = self.readout.replace(write.word);
                self.step(Step::Readout(write.word & !was));
            }
            ctrl::OFFSET => self.step(Step::Power(if write.word & ctrl::POWER_UP_MASK == 0 {
                PowerUp::Disabled
            } else {
                PowerUp::Enabled
            })),
            other => panic!("a store at {other:#x}"),
        }
    }

    fn read(&self, _: &mut BlockWords<'_>, _: &Read) {}
}

type Log = JournalLog<Chip>;

/// What the sensor stands on.
struct Wired<'l>(&'l Log);

impl<'l> Supply for Wired<'l> {
    type Place = Hooked<'l, Log, Unit>;
    type Clocked = ();
    type On<'s>
        = Fed<'s, 'l>
    where
        Self: 's;

    fn with_clock(&mut self) -> Fed<'_, 'l> {
        self.0.answers().step(Step::ClockOpen);
        Fed(self)
    }

    fn on(&mut self, settle: impl FnOnce()) -> Fed<'_, 'l> {
        let mut on = Fed(self);
        on.power_on(settle);
        on
    }
}

/// The sensor with its clock open.
struct Fed<'s, 'l>(&'s mut Wired<'l>);

impl<'l> Supplied for Fed<'_, 'l> {
    type Supply = Wired<'l>;
    type Clocked = ();

    fn power_on(&mut self, settle: impl FnOnce()) {
        let chip = self.0.0.answers();
        chip.step(Step::SideHeld);
        settle();
        for step in [Step::SideOn, Step::ClockOpen, Step::Reset] {
            chip.step(step);
        }
        chip.readout.set(0);
    }

    fn clocked(&self) -> &() {
        &()
    }

    fn supply(&self) -> &Wired<'l> {
        self.0
    }
}

impl Drop for Fed<'_, '_> {
    fn drop(&mut self) {
        let chip = self.0.0.answers();
        chip.step(Step::ClockClosed);
        chip.step(Step::SideOff);
    }
}

/// The end of a future whose waits end at once.
fn end<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(ended) => ended,
        Poll::Pending => panic!("the journal's timer ends a wait at once"),
    }
}

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

/// `body` with the sensor, untouched, what it stands on, and the time.
fn with(
    body: impl for<'l> FnOnce(&'l Log, &mut ShutSensor<Hooked<'l, Log, Unit>>, &mut Wired<'l>),
) {
    let log = Log::new(Chip::default());
    let log = &log;
    let mut sensor = ShutSensor::new(Control::new(Block::hooked_at(log, Unit)));
    body(log, &mut sensor, &mut Wired(log));
}

/// `body` with the sensor taken, its steps forgotten.
fn over(body: impl for<'l> FnOnce(&'l Log, TemperatureSensor<'_, Wired<'l>>)) {
    with(|log, sensor, supply| {
        let sensor = TemperatureSensor::take(sensor, supply);
        assert_eq!(log.answers().take_steps(), TAKEN);
        body(log, sensor);
    });
}

const ON: [Step; 6] = [
    Step::SideHeld,
    Step::Settle,
    Step::SideOn,
    Step::ClockOpen,
    Step::Reset,
    Step::Power(PowerUp::Enabled),
];
/// The take: a switch-off whose first store finds the sensor's clock open.
const TAKEN: [Step; 4] = [
    Step::ClockOpen,
    Step::Power(PowerUp::Disabled),
    Step::ClockClosed,
    Step::SideOff,
];
const OFF: [Step; 3] = [
    Step::Power(PowerUp::Disabled),
    Step::ClockClosed,
    Step::SideOff,
];

/// The settle between the analog side's reset and its power, as a step.
fn settle(log: &Log) -> impl FnOnce() {
    || log.answers().step(Step::Settle)
}

#[test]
fn a_power_on_and_its_end_are_the_override_s_and_the_second_is_as_the_first() {
    over(|log, mut sensor| {
        for _ in 0..2 {
            drop(sensor.power_on(settle(log), log));
            assert_eq!(log.answers().take_steps(), [&ON[..], &OFF[..]].concat());
        }
    });
}

/// The registration's power-on opens the PHY's readout first: the register bank, the clock, the
/// readout, the conversion.
#[test]
fn the_registration_s_power_on_opens_the_phy_s_readout_first() {
    over(|log, mut sensor| {
        drop(sensor.power_on_for_registration(settle(log), log));
        let steps = log.answers().take_steps();
        let [bank, clock, readout, conversion, rest @ ..] = steps.as_slice() else {
            panic!("{steps:?}");
        };
        assert_eq!(
            [*bank, *clock, *readout, *conversion],
            [
                Step::Readout(clk_conf::CLK_EN_MASK),
                Step::ClockOpen,
                Step::Readout(clk_conf::BIT_23_OPAQUE_MASK),
                Step::Readout(clk_conf::BIT_9_OPAQUE_MASK),
            ]
        );
        assert_eq!(rest, [&ON[..], &OFF[..]].concat());
    });
}

/// The guard is there from the first write: a settle that does not return leaves the clock and the
/// analog side off, of either power-on. The sensor's own power is written only where its clock was
/// open: a registration's.
#[test]
fn a_power_on_that_is_cut_short_leaves_the_sensor_off() {
    for for_registration in [false, true] {
        over(|log, mut sensor| {
            let cut = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                let never = || std::panic::resume_unwind(std::boxed::Box::new(()));
                drop(if for_registration {
                    sensor.power_on_for_registration(never, log)
                } else {
                    sensor.power_on(never, log)
                });
            }));
            assert!(cut.is_err());
            let steps = log.answers().take_steps();
            let held = steps
                .iter()
                .position(|step| *step == Step::SideHeld)
                .expect("the side's reset was held");
            let behind = &steps[held + 1..];
            if for_registration {
                assert_eq!(behind, OFF);
            } else {
                assert_eq!(behind, [Step::ClockClosed, Step::SideOff]);
            }
        });
    }
}

/// How long the sensor is waited for from here.
fn waited(log: &Log, powered: &mut Powered<'_, Wired<'_>>) -> Duration {
    let from = Clock::now(log);
    drop(end(powered.settled(log)));
    Clock::now(log).saturating_duration_since(from)
}

fn passed(log: &Log, time: Duration) {
    log.time()
        .advance(oer_portable_machine_model::RunDuration::from_micros(
            time.as_micros(),
        ));
}

const NOTHING: Duration = Duration::from_micros(0);

#[test]
fn behind_a_power_on_what_is_left_of_its_time_is_waited_once() {
    over(|log, mut sensor| {
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        passed(log, Duration::from_micros(150));
        assert_eq!(waited(log, &mut powered), Duration::from_micros(50));
        assert_eq!(waited(log, &mut powered), NOTHING);
        // A new power-on has its own time.
        drop(powered);
        let mut powered = sensor.power_on(|| {}, log);
        assert_eq!(waited(log, &mut powered), BEHIND_POWER_ON);
        drop(powered);
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        passed(log, BEHIND_POWER_ON);
        assert_eq!(waited(log, &mut powered), NOTHING);
    });
}

/// The wait begins where the operation gives the sensor back, not at the write, and a new power-on
/// forgets it.
#[test]
fn a_range_written_is_waited_for_from_the_sensor_s_return() {
    over(|log, mut sensor| {
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        let mut settled = end(powered.settled(log));
        settled.reader().range_is_written();
        // The operation goes on, and gives the sensor back.
        passed(log, Duration::from_micros(1_000));
        drop(settled);
        assert_eq!(waited(log, &mut powered), BEHIND_A_RANGE);
        assert_eq!(waited(log, &mut powered), NOTHING);
        end(powered.settled(log)).reader().range_is_written();
        drop(powered);
        let mut powered = sensor.power_on(|| {}, log);
        assert_eq!(waited(log, &mut powered), BEHIND_POWER_ON);
        assert_eq!(waited(log, &mut powered), NOTHING);
    });
}

#[test]
fn a_reading_moves_nothing() {
    over(|log, mut sensor| {
        let mut powered = sensor.power_on_for_registration(|| {}, log);
        let mut settled = end(powered.settled(log));
        let _code = settled.reader().code();
        drop(settled);
        assert_eq!(waited(log, &mut powered), NOTHING);
    });
}

/// A start without an executor: what is left is asked of its hold, once, and a hold that
/// fails gives no reading and leaves the time as it was.
#[test]
fn a_start_holds_for_what_is_left_and_no_longer() {
    over(|log, mut sensor| {
        let mut powered = sensor.power_on(|| {}, log);
        passed(log, Duration::from_micros(150));
        assert!(powered.settled_by(log, Err).is_err());
        let mut held = None;
        let hold = |left| {
            held = Some(left);
            passed(log, left);
            Ok::<_, ()>(())
        };
        drop(powered.settled_by(log, hold).expect("it is held"));
        assert_eq!(held, Some(Duration::from_micros(50)));
        let never = |_| -> Result<(), ()> { panic!("nothing is left") };
        drop(powered.settled_by(log, never).expect("it is ready"));
    });
}
