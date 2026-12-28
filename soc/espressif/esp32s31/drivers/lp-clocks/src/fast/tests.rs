//! The selection over the register journal: its write, and the settle behind it.

use std::vec::Vec;

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, RunDuration, Unmarked, offset};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_pac::lp_aonclkrst::{LpAonRadioClock, root_clk_conf};
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_family_boot::wait::{BootBudget, TICK};

use super::*;

const SELECTOR: Offset = offset!(root_clk_conf::OFFSET);

const PROFILE: Profile = Profile {
    source: LpFastSource::Xtal,
    settle: match BootWait::new("lp-fast-switch", Duration::from_micros(3)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero bound"),
    },
};

/// What a selection answered, wrote and held.
struct Run {
    answered: Result<(), WaitFailure>,
    writes: Vec<Offset>,
    /// The holds, each with the accesses before it, and all the accesses.
    held: Vec<(usize, RunDuration)>,
    accesses: usize,
}

/// Select with `spent` of the boot's budget already gone.
fn run(spent: Duration) -> Run {
    let mut log = JournalLog::<_, Unmarked>::new(AsWritten);
    let block = log.block(regions::lp_aon_clkrst::REGION, 0);
    let clock = log.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, budget());
    log.time()
        .advance(u32::try_from(spent.as_micros()).expect("the budget fits the counter"));
    let mut owner = LpFastClock::new(LpAonRadioClock::new(
        Block::hooked(&log, block).expect("the journal holds the block"),
    ));
    let answered = select(&mut owner, &PROFILE, &deadline);
    let accesses = log.accesses();
    let writes = accesses
        .iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| access.offset)
        .collect();
    Run {
        answered,
        writes,
        held: log.spun_at(),
        accesses: accesses.len(),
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
    assert_eq!(run.writes, [SELECTOR]);
    let settle = PROFILE.settle.bound().as_micros() + TICK.as_micros();
    assert_eq!(run.held, [(run.accesses, RunDuration::from_micros(settle))]);
}

#[test]
fn a_spent_deadline_refuses_the_settle_after_the_source_is_written() {
    let run = run(budget().duration());
    assert_eq!(
        run.answered,
        Err(WaitFailure::DeadlineExceeded("lp-fast-switch"))
    );
    assert_eq!(run.writes.len(), 1);
    assert_eq!(run.held, []);
}
