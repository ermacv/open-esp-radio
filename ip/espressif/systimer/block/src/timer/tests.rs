//! The system timer over the journal of its accesses, and over host memory from SYSTIMER's
//! base. The register offsets and masks are the generated ones.

use std::vec::Vec;

use oer_ip_espressif_systimer_access_order::{AlarmPart, AlarmTarget, Count, LatchStuck};
use oer_portable_machine_mmio::{At, Block, Instance, InterruptSource, SourceNumber, hook::Hooked};
use oer_portable_machine_model::{Answers, BlockWords, Direction, JournalLog, Read, Write, offset};

use super::{Divisions, Interrupt0, Interrupt1, Interrupt2, Started, SystemTimer};
use crate::registers::{
    self, Outputs, SIZE, comp_load, conf, int_clr, int_ena, target_conf, target_hi, target_lo,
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
        if usize::try_from(read.offset.get()).is_ok_and(|offset| offset == unit0_op::OFFSET) {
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

/// What `body` stores in the timer's words, in its order, by a word's offset.
fn stores(
    valid: bool,
    body: impl for<'a> FnOnce(SystemTimer<Hooked<'a, Log, Unit>, 16>),
) -> Vec<(usize, u32)> {
    let log = JournalLog::new(Chip { valid });
    body(timer(&log));
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| (usize::try_from(access.offset.get()).unwrap(), access.value))
        .filter(|(offset, _)| *offset != unit0_op::OFFSET)
        .collect()
}

const WORK: u32 =
    conf::TARGET0_WORK_EN_MASK | conf::TARGET1_WORK_EN_MASK | conf::TARGET2_WORK_EN_MASK;
const ENABLES: u32 =
    int_ena::TARGET0_INT_ENA_MASK | int_ena::TARGET1_INT_ENA_MASK | int_ena::TARGET2_INT_ENA_MASK;

/// The shared words are written once, the comparators' work behind their far targets and
/// their interrupts last, each behind its stale cause's clear.
#[test]
fn a_start_loads_far_targets_then_lets_the_comparators_work_and_raise() {
    let stores = stores(true, |timer| {
        let started = timer.start().expect("the latch is valid");
        assert_eq!(started.enables.work(), [true; 3], "read back as written");
        assert_eq!(started.enables.interrupts(), [true; 3]);
    });
    let at = |offset: usize| {
        stores
            .iter()
            .enumerate()
            .filter(|(_, store)| store.0 == offset)
            .map(|(at, store)| (at, store.1))
            .collect::<Vec<_>>()
    };
    let (work, enables) = (at(conf::OFFSET), at(int_ena::OFFSET));
    assert_eq!((work.len(), enables.len()), (1, 1), "each once: {stores:?}");
    let at_reset = |offset| oer_ip_espressif_testing_words::SYSTIMER.at_reset(offset);
    assert_eq!(
        (work[0].1, enables[0].1),
        (at_reset(offset!(conf::OFFSET)) | WORK, ENABLES)
    );
    assert_eq!(enables[0].0, stores.len() - 1, "the enables are the last");
    for comparator in 0..3 {
        let load = at(comp_load::OFFSET + 4 * comparator);
        assert!(load.len() == 1 && load[0].0 < work[0].0);
        let [(high, far)] = at(target_hi::OFFSET + 8 * comparator)[..] else {
            panic!("one target");
        };
        assert!(high < load[0].0 && far > 0, "years ahead");
        assert_eq!(at(target_conf::OFFSET + 4 * comparator).len(), 1);
    }
    let clears = at(int_clr::OFFSET);
    assert_eq!(clears.len(), 3);
    assert!(clears.iter().all(|(at, _)| *at > work[0].0));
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
        let mut before = 0;
        let stores = stores(true, |timer| {
            let Ok(Started { mut alarms, .. }) = timer.start() else {
                panic!("the latch is valid");
            };
            before = 1;
            let at = Count::new(0x000a_bcde_1234_5678);
            match comparator {
                0 => alarms.alarm0.target.load(at),
                1 => alarms.alarm1.target.load(at),
                _ => alarms.alarm2.target.load(at),
            }
        });
        assert_eq!(before, 1);
        let load = &stores[stores.len() - 3..];
        assert_eq!(
            load,
            [
                (target_hi::OFFSET + 8 * comparator, 0x000a_bcde),
                (target_lo::OFFSET + 8 * comparator, 0x1234_5678),
                (comp_load::OFFSET + 4 * comparator, comp_load::LOAD_MASK),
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
        [
            (int_clr::OFFSET, int_clr::TARGET2_INT_CLR_MASK),
            (int_clr::OFFSET, int_clr::TARGET0_INT_CLR_MASK),
            (int_clr::OFFSET, int_clr::TARGET1_INT_CLR_MASK),
        ]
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
    let last = log.accesses().pop().expect("the strobe");
    assert_eq!(
        (last.direction, last.value),
        (Direction::Write, unit0_op::TIMER_UNIT0_UPDATE_MASK)
    );
}
