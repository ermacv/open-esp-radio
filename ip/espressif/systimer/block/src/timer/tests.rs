//! The system timer over the journal of its accesses, and over host memory from SYSTIMER's
//! base.

use std::vec::Vec;

use oer_ip_espressif_systimer_access_order::{
    AlarmPart, AlarmTarget, Count, Forwarded, LatchStuck,
};
use oer_portable_machine_mmio::{At, Block, Instance, InterruptSource, SourceNumber, hook::Hooked};
use oer_portable_machine_model::{Answers, BlockWords, JournalLog, Probe, Read, Write, offset};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::Index;

use super::{Divisions, Interrupt0, Interrupt1, Interrupt2, Started, SystemTimer};
use crate::registers::{
    self, Outputs, SIZE, conf,
    dictionaries::{ComparatorInterrupt, ComparatorWork},
    target_conf::{PeriodMode, TimerUnitSel},
    unit0_op,
};

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

/// The words of a timer whose counter stands, its latch valid or never.
struct Chip {
    valid: bool,
}

impl Answers for Chip {
    fn facts(
        &self,
        _: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        Some(&oer_ip_espressif_testing_words::SYSTIMER)
    }

    fn written(&self, _: &mut BlockWords<'_>, _: &Write) {}
    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        if read.offset == offset!(unit0_op::OFFSET) {
            let valid = if self.valid {
                unit0_op::TIMER_UNIT0_VALUE_VALID_MASK
            } else {
                0
            };
            block.set(read.offset, valid);
        }
    }
}

type Log = JournalLog<Chip>;

/// The timer over the block's memory in `log`.
fn timer(log: &Log) -> SystemTimer<Hooked<'_, Log, Unit>, 16> {
    macro_rules! part {
        ($part:ident) => {
            registers::$part::new(Block::hooked_at(log, Unit))
        };
    }
    SystemTimer::new(Divisions {
        group: part!(Group),
        target0: part!(Target0),
        target1: part!(Target1),
        target2: part!(Target2),
        latch: part!(CounterLatch),
        events: part!(InterruptEvents),
    })
}

/// What a store in the timer's words did, a comparator by its number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// The counter's latch is asked.
    Latch,
    CounterHigh(u32),
    CounterLow(u32),
    CounterLoad,
    Mode(u8, PeriodMode, TimerUnitSel),
    High(u8, u32),
    Low(u8, u32),
    Load(u8),
    Work(conf::R),
    Clear(u8),
    Enable([ComparatorInterrupt; 3]),
}

/// What `log` holds, each store by its register's name.
fn told(log: &Log) -> Vec<Step> {
    macro_rules! part {
        ($part:ident, $at:ident) => {
            registers::$part::<Hooked<'_, Probe, Unit>>::new(Block::hooked_at($at, Unit))
        };
    }
    macro_rules! mode {
        ($number:literal) => {
            |at: &Probe| {
                let mode = part!(Group, at).read_target_conf(Index::constant::<$number>());
                Step::Mode($number, mode.period_mode(), mode.timer_unit_sel())
            }
        };
    }
    macro_rules! strobe {
        ($part:ident, $strobe:ident, $step:expr) => {
            |at: &Probe| {
                part!($part, at).$strobe();
                $step
            }
        };
    }
    let told = log.told(&[
        strobe!(
            CounterLatch,
            trigger_unit0_op_timer_unit0_update,
            Step::Latch
        ),
        |at| {
            Step::CounterHigh(
                part!(Group, at)
                    .read_unit0_load_hi()
                    .timer_unit0_load_hi()
                    .get(),
            )
        },
        |at| Step::CounterLow(part!(Group, at).read_unit0_load_lo().timer_unit0_load_lo()),
        strobe!(
            Group,
            trigger_unit0_load_timer_unit0_load,
            Step::CounterLoad
        ),
        mode!(0),
        mode!(1),
        mode!(2),
        |at| Step::High(0, part!(Target0, at).read_target0_hi().hi().get()),
        |at| Step::High(1, part!(Target1, at).read_target1_hi().hi().get()),
        |at| Step::High(2, part!(Target2, at).read_target2_hi().hi().get()),
        |at| Step::Low(0, part!(Target0, at).read_target0_lo().lo()),
        |at| Step::Low(1, part!(Target1, at).read_target1_lo().lo()),
        |at| Step::Low(2, part!(Target2, at).read_target2_lo().lo()),
        strobe!(Target0, trigger_comp0_load_load, Step::Load(0)),
        strobe!(Target1, trigger_comp1_load_load, Step::Load(1)),
        strobe!(Target2, trigger_comp2_load_load, Step::Load(2)),
        |at| Step::Work(part!(Group, at).read_conf()),
        strobe!(
            InterruptEvents,
            trigger_int_clr_target0_int_clr,
            Step::Clear(0)
        ),
        strobe!(
            InterruptEvents,
            trigger_int_clr_target1_int_clr,
            Step::Clear(1)
        ),
        strobe!(
            InterruptEvents,
            trigger_int_clr_target2_int_clr,
            Step::Clear(2)
        ),
        |at| {
            let word = part!(Group, at).read_int_ena();
            Step::Enable([
                word.target0_int_ena(),
                word.target1_int_ena(),
                word.target2_int_ena(),
            ])
        },
    ]);
    told.into_iter().map(|(_, step)| step).collect()
}

/// What `body` stores in the timer's words, in its order, but for the counter's latch.
fn stores(
    valid: bool,
    body: impl for<'a> FnOnce(SystemTimer<Hooked<'a, Log, Unit>, 16>),
) -> Vec<Step> {
    let log = JournalLog::new(Chip { valid });
    body(timer(&log));
    let mut told = told(&log);
    told.retain(|step| *step != Step::Latch);
    told
}

/// The shared words are written once, the comparators' work behind their far targets and
/// their interrupts last, each behind its stale cause's clear.
#[test]
fn a_start_loads_far_targets_then_lets_the_comparators_work_and_raise() {
    let stores = stores(true, |timer| {
        let started = timer.start().expect("the latch is valid");
        assert_eq!(started.enables.work(), [true; 3], "read back as written");
        assert_eq!(started.enables.interrupts(), [true; 3]);
    });
    let mut expected: Vec<_> = (0..3)
        .map(|comparator| Step::Mode(comparator, PeriodMode::Target, TimerUnitSel::Unit0))
        .collect();
    for comparator in 0..3 {
        let far = stores.iter().find_map(|step| match step {
            Step::High(of, far) if *of == comparator => Some(*far),
            _ => None,
        });
        let far = far.filter(|far| *far > 0).expect("years ahead");
        let low = stores.iter().find_map(|step| match step {
            Step::Low(of, low) if *of == comparator => Some(*low),
            _ => None,
        });
        expected.extend([
            Step::High(comparator, far),
            Step::Low(comparator, low.expect("a target")),
            Step::Load(comparator),
        ]);
    }
    // The comparators' work over what the reset leaves beside it.
    let beside = JournalLog::new(Chip { valid: true });
    let mut group = registers::Group::new(Block::hooked_at(&beside, Unit));
    group.modify_conf(|conf| {
        conf.set_target0_work_en(ComparatorWork::Enabled)
            .set_target1_work_en(ComparatorWork::Enabled)
            .set_target2_work_en(ComparatorWork::Enabled);
    });
    expected.push(Step::Work(group.read_conf()));
    expected.extend((0..3).map(Step::Clear));
    expected.push(Step::Enable([ComparatorInterrupt::Enabled; 3]));
    assert_eq!(stores, expected);
}

#[test]
fn a_latch_that_does_not_settle_starts_nothing() {
    let stores = stores(false, |timer| {
        assert!(matches!(timer.start(), Err(LatchStuck)));
    });
    assert_eq!(stores, []);
}

/// A comparator's load is its own three words: the target, high and low, then the strobe. No
/// word of another comparator, and none that they share.
#[test]
fn a_load_writes_the_comparator_s_own_words_alone_and_strobes_last() {
    for comparator in 0..3 {
        let stores = stores(true, |timer| {
            let Ok(Started { mut alarms, .. }) = timer.start() else {
                panic!("the latch is valid");
            };
            let at = Count::new(0x000a_bcde_1234_5678);
            match comparator {
                0 => alarms.alarm0.target.load(at),
                1 => alarms.alarm1.target.load(at),
                _ => alarms.alarm2.target.load(at),
            }
        });
        assert_eq!(
            stores[stores.len() - 3..],
            [
                Step::High(comparator, 0x000a_bcde),
                Step::Low(comparator, 0x1234_5678),
                Step::Load(comparator),
            ]
        );
    }
}

#[test]
fn each_interrupt_clears_its_own_bit_and_names_its_source() {
    let stores = stores(true, |timer| {
        let mut alarms = timer.start().expect("the latch is valid").alarms;
        alarms.alarm2.interrupt.acknowledge();
        alarms.alarm0.interrupt.acknowledge();
        alarms.alarm1.interrupt.acknowledge();
    });
    assert_eq!(
        stores[stores.len() - 3..],
        [Step::Clear(2), Step::Clear(0), Step::Clear(1)]
    );
    struct Bound;
    impl Instance for Bound {
        const BASE: usize = 0x1000;
        const BYTES: usize = 0x1000;
    }
    impl Outputs for Bound {
        const TARGET0: SourceNumber = SourceNumber::new(7);
        const TARGET1: SourceNumber = SourceNumber::new(8);
        const TARGET2: SourceNumber = SourceNumber::new(9);
    }
    assert_eq!(
        [
            <Interrupt0<At<Bound>> as InterruptSource>::SOURCE,
            <Interrupt1<At<Bound>> as InterruptSource>::SOURCE,
            <Interrupt2<At<Bound>> as InterruptSource>::SOURCE,
        ],
        [Bound::TARGET0, Bound::TARGET1, Bound::TARGET2]
    );
}

#[test]
fn the_counter_strobes_its_update_alone() {
    let log = JournalLog::new(Chip { valid: true });
    let counter = timer(&log).counter;
    assert!(counter.valid());
    counter.update();
    assert_eq!(told(&log).last(), Some(&Step::Latch));
}

/// The way forward is the counter's three words behind the start's, high, low and the strobe, and no other.
#[test]
fn the_counter_goes_forward_by_its_own_three_words() {
    let start = stores(true, |timer| {
        let _started = timer.start().expect("the latch is valid");
    });
    let moved = stores(true, |timer| {
        let Started {
            counter,
            mut enables,
            ..
        } = timer.start().expect("the latch is valid");
        // Sixteen steps a microsecond, over a counter that stands at zero.
        let moved = enables.forward(&counter, Duration::from_micros((1 << 30) + 1));
        assert_eq!(moved, Forwarded::Moved);
        let still = enables.forward(&counter, Duration::from_micros(1));
        assert_eq!(still, Forwarded::TooShort);
    });
    assert_eq!(moved[..start.len()], start);
    assert_eq!(
        moved[start.len()..],
        [
            Step::CounterHigh(4),
            Step::CounterLow(16),
            Step::CounterLoad
        ]
    );
}
