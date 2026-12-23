//! The selection over the register journal, each write with its time.

use core::cell::RefCell;
use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{Answers, JournalLog, Read, Unmarked, Write, offset};
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_model::VirtualCounter;
use oer_portable_time_values::{Duration, Instant};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::lp_aonclkrst::{LpAonRadioClock, root_clk_conf};
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_family_boot::wait::BootBudget;

use super::*;

const SELECTOR: Offset = offset!(root_clk_conf::OFFSET);

const PROFILE: Profile = Profile {
    source: LpFastSource::Xtal,
    settle: match BootWait::new("lp-fast-switch", Duration::from_micros(3)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    },
};

/// A write's place and its time in microseconds.
#[derive(Clone, Copy, Debug)]
struct Written {
    offset: Offset,
    at: u64,
}

/// Every word as written, and each write with its time.
#[derive(Default)]
struct Timed(RefCell<Vec<Written>>);

impl Answers for Timed {
    fn written(&self, write: &Write) {
        self.0.borrow_mut().push(Written {
            offset: write.offset,
            at: write.now.as_micros(),
        });
    }

    fn answer(&self, read: &Read) -> u32 {
        read.written()
    }
}

/// The journal's time, moved a microsecond at every read.
struct Ticking<'a>(&'a VirtualCounter);

impl Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        self.0.advance(1);
        Instant::from_micros(u64::from(self.0.sample()))
    }
}

/// What a selection answered and wrote, and when it ended.
struct Run {
    answered: Result<(), WaitFailure>,
    writes: Vec<Written>,
    ended: u64,
}

/// Select with `spent` of the boot's budget already gone.
fn run(spent: Duration) -> Run {
    let mut log = JournalLog::<_, Unmarked>::new(Timed::default());
    let block = log.block(regions::lp_aon_clkrst::REGION, 0);
    let clock = Ticking(log.time());
    let deadline = BootDeadline::start(&clock, budget());
    log.time()
        .advance(u32::try_from(spent.as_micros()).expect("the budget fits the counter"));
    let mut owner = LpFastClock::new(LpAonRadioClock::new(
        Block::hooked(&log, block).expect("the journal holds the block"),
    ));
    let answered = select(&mut owner, &PROFILE, &deadline);
    let ended = u64::from(log.time().sample());
    let writes = log.answers().0.borrow().clone();
    Run {
        answered,
        writes,
        ended,
    }
}

fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(10), Duration::from_secs(9))
        .expect("the budget lies below the watchdog")
}

#[test]
fn the_source_is_written_once_and_the_settle_held_after_it() {
    let run = run(Duration::ZERO);
    assert_eq!(run.answered, Ok(()));
    let [Written { offset, at }] = run.writes[..] else {
        panic!("one write: {:?}", run.writes);
    };
    assert_eq!(offset, SELECTOR);
    assert!(run.ended.saturating_sub(at) >= PROFILE.settle.bound().as_micros());
}

#[test]
fn a_spent_deadline_refuses_the_settle_after_the_source_is_written() {
    let run = run(budget().duration());
    assert_eq!(
        run.answered,
        Err(WaitFailure::DeadlineExceeded("lp-fast-switch"))
    );
    assert_eq!(run.writes.len(), 1);
}
