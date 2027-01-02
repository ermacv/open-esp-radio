//! The selection over the register journal: its write, and the settle behind it.

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Probe, RunDuration, Unmarked};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_pac::lp_aonclkrst::{LpAonRadioClock, root_clk_conf::FastClkSel};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_family_boot::wait::{BootBudget, TICK};

use super::*;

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
    /// Each store of the selector, by its source.
    writes: Vec<Option<FastClkSel>>,
    /// The holds, each with the accesses before it, and all the accesses.
    held: Vec<(usize, RunDuration)>,
    accesses: usize,
}

/// Select with `spent` of the boot's budget already gone.
fn run(spent: Duration) -> Run {
    let log = JournalLog::<_, Unmarked>::new(FromFacts);
    let clock = log.read_time();
    let deadline =
        BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, budget());
    log.time()
        .advance(RunDuration::from_micros(spent.as_micros()));
    let mut owner = LpFastClock::new(LpAonRadioClock::new(Block::hooked_at(
        &log,
        instances::LpAonClkrst,
    )));
    let answered = select(&mut owner, &PROFILE, &deadline);
    let writes = log.told(&[|at| {
        LpAonRadioClock::<Hooked<'_, Probe, instances::LpAonClkrst>>::new(Block::hooked(at))
            .read_root_clk_conf()
            .fast_clk_sel_variant()
    }]);
    Run {
        answered,
        writes: writes.into_iter().map(|(_, source)| source).collect(),
        held: log.spun_at(),
        accesses: log.accesses().len(),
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
    assert_eq!(run.writes, [Some(FastClkSel::Xtal)]);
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

/// A clock that goes on by a microsecond a look.
#[derive(Default)]
struct Ticking(core::cell::Cell<u64>);
impl Clock for Ticking {
    fn now(&self) -> oer_portable_time_values::Instant {
        self.0.set(self.0.get() + 1);
        oer_portable_time_values::Instant::from_micros(self.0.get())
    }
}

/// On the oscillator for as long as the guard lives, and on the crystal behind it, whatever stood there.
#[test]
fn the_lp_clock_leaves_the_crystal_for_the_guard_s_life() {
    type Log = JournalLog<FromFacts, Unmarked>;
    let source = |log: &Log| {
        LpAonRadioClock::<Hooked<'_, Log, instances::LpAonClkrst>>::new(Block::hooked(log))
            .read_root_clk_conf()
            .fast_clk_sel_variant()
    };
    let budget = BootBudget::below(Duration::from_millis(1), Duration::from_secs(1))
        .expect("below its watchdog");
    for found in [0, u32::MAX] {
        let log = Log::new(FromFacts);
        log.fill(found);
        let clock = Ticking::default();
        let fast = LpFastClock::new(LpAonRadioClock::new(Block::hooked_at(
            &log,
            instances::LpAonClkrst,
        )));
        let level = RcFast::of(fast, budget, &clock);
        assert_eq!(source(&log), Some(FastClkSel::RcFast));
        drop(level);
        assert_eq!(source(&log), Some(FastClkSel::Xtal));
    }
}
