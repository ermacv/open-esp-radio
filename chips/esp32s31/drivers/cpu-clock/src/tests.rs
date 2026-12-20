//! The CPU clock's set-up over a journal of register accesses, its four
//! blocks answered by device models ([`model`]): what the hardware saw, in
//! order, and what the bring-up answered.

mod model;

use std::vec::Vec;

use oer_chips_esp32s31_ip_hp_alive_sys::PllGates;
use oer_chips_esp32s31_ip_hp_sys_clkrst::{BootClocks, BusDividers, CpuRoot, MemDivider};
use oer_chips_esp32s31_ip_lp_aon_clkrst::{CpllDivider, CpllDividers};
use oer_chips_esp32s31_ip_pmu::{ActivePower, BootPower, Plls};
use oer_chips_esp32s31_pac::{
    hp_alive_sys::HpAliveSysPllClock, hp_sys_clkrst::HpSysClkrstBootClock,
    lp_aonclkrst::LpAonClkrstCpll, pmu::PmuActiveCkPower, pmu::PmuBootClock,
};
use oer_chips_family_boot::wait::{BootBudget, BootDeadline, BootWait, WaitFailure};
use oer_portable_bounded::bits::U32;
use oer_portable_mmio::Block;
use oer_portable_time::{Duration, Instant};
use oer_portable_time_virtual::VirtualClock;
use oer_tools_test_journal::{Direction, JournalLog};

use super::{
    BootFailure, ClockFailure, ClockStart, ClockWaits, CpuClockDevices, CpuClockFailure,
    RESET_DIVIDERS, RESET_ROOT, bring_up,
};
use model::{Calibration, ClockTree, HP_ALIVE_SYS, HP_SYS_CLKRST, LP_AON_CLKRST, PMU};
use model::{Seen, Selector, Tie, Update};

/// Virtual time that moves a microsecond at every read.
struct Ticking<'a>(&'a VirtualClock);

impl oer_portable_clock::Clock for Ticking<'_> {
    fn now(&self) -> Instant {
        self.0
            .advance(Duration::from_micros(1))
            .expect("the test's virtual time does not overflow")
    }
}

const fn wait(name: &'static str, bound: Duration) -> BootWait {
    match BootWait::new(name, bound) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
}

const WAITS: ClockWaits = ClockWaits {
    calibration: wait("cpll-calibration", Duration::from_micros(100)),
    calibration_settle: wait("cpll-settle", Duration::from_micros(10)),
    update: wait("clock-update", Duration::from_micros(100)),
};

/// The wanted clock: the CPU PLL at 320 MHz, the CPU at half of it.
const ROOT: CpuRoot = CpuRoot::Cpll;
const DIVIDERS: BusDividers = BusDividers {
    cpu: 1,
    mem: MemDivider::Same,
    sys: 1,
    apb: 1,
};
const PAIR: CpllDividers = CpllDividers {
    feedback: 8,
    reference: U32::constant::<1>(),
};

/// How an earlier stage left the clock.
#[derive(Clone, Copy, Debug)]
enum Found {
    /// The crystal undivided, every word as the reset leaves it.
    Rom,
    /// The wanted root and pair, other dividers: the vendor's loader.
    Loader,
    /// The wanted root and dividers over another pair.
    OtherPair,
    /// Another root over the wanted dividers and pair.
    OtherRoot,
    /// Every word as wanted.
    Wanted,
}

/// One run of the bring-up over the models.
struct Run<'a> {
    log: JournalLog<ClockTree<'a>>,
    answered: Result<ClockStart, CpuClockFailure>,
    /// The accesses the test made to leave the clock as found.
    found: usize,
}

impl Run<'_> {
    /// What the hardware saw from the bring-up's first write on.
    fn seen(&self) -> Vec<Seen> {
        self.log
            .answers()
            .seen()
            .into_iter()
            .skip_while(|seen| !matches!(seen, Seen::Update(..)))
            .collect()
    }

    /// The bring-up's writes.
    fn writes(&self) -> usize {
        self.log
            .accesses()
            .iter()
            .skip(self.found)
            .filter(|access| access.direction == Direction::Write)
            .count()
    }
}

/// Leave the clock as `found` through the devices, then bring it up over
/// the models.
fn run<'a>(clock: &'a VirtualClock, tree: ClockTree<'a>, found: Found) -> Run<'a> {
    let mut log = JournalLog::new(tree);
    let hp = log.block(HP_SYS_CLKRST, 0);
    let aon = log.block(LP_AON_CLKRST, 0);
    let alive = log.block(HP_ALIVE_SYS, 0);
    let pmu = log.block(PMU, 0);
    let (answered, found_at) = {
        let log = &log;
        let mut clocks = BootClocks::new(HpSysClkrstBootClock::new(
            Block::hooked(log, hp).expect("held"),
        ));
        let mut divider =
            CpllDivider::new(LpAonClkrstCpll::new(Block::hooked(log, aon).expect("held")));
        let mut gates = PllGates::new(HpAliveSysPllClock::new(
            Block::hooked(log, alive).expect("held"),
        ));
        let mut power = BootPower::new(PmuBootClock::new(Block::hooked(log, pmu).expect("held")));
        let mut active = ActivePower::<Plls, _>::new(PmuActiveCkPower::new(
            Block::hooked(log, pmu).expect("held"),
        ));
        let other = CpllDividers {
            feedback: 15,
            reference: U32::constant::<2>(),
        };
        let slower = BusDividers { cpu: 3, ..DIVIDERS };
        match found {
            Found::Rom => {}
            Found::Loader => {
                clocks.stage(ROOT, slower);
                divider.set_dividers(PAIR);
            }
            Found::OtherPair => {
                clocks.stage(ROOT, DIVIDERS);
                divider.set_dividers(other);
            }
            Found::OtherRoot => {
                clocks.stage(CpuRoot::RcFast, DIVIDERS);
                divider.set_dividers(PAIR);
            }
            Found::Wanted => {
                clocks.stage(ROOT, DIVIDERS);
                divider.set_dividers(PAIR);
            }
        }
        let found_at = log.accesses().len();
        let ticking = Ticking(clock);
        let budget = BootBudget::below(Duration::from_millis(10), Duration::from_secs(9))
            .expect("below the watchdog");
        let deadline = BootDeadline::start(&ticking, budget);
        let answered = bring_up(
            CpuClockDevices {
                clocks: &mut clocks,
                divider: &mut divider,
                gates: &mut gates,
                power: &mut power,
                active: &mut active,
            },
            ROOT,
            DIVIDERS,
            Some(PAIR),
            WAITS,
            &deadline,
        );
        (answered, found_at)
    };
    Run {
        log,
        answered,
        found: found_at,
    }
}

fn tree(clock: &VirtualClock, update: Update, calibration: Calibration) -> ClockTree<'_> {
    ClockTree::new(clock, 0, update, calibration, Selector::Follows)
}

/// The one set-up: the reset clock through one update, the pair, the ties
/// in their order, the gate, the active-state power, the calibration run
/// on the crystal and stopped after its settle, then the wanted clock
/// through one update.
fn assert_set_up(seen: &[Seen]) {
    let (stop, rest) = seen.split_at(8);
    assert_eq!(
        stop,
        [
            Seen::Update(RESET_ROOT, RESET_DIVIDERS),
            Seen::Pair(PAIR),
            Seen::CpuTie(Tie::Power),
            Seen::CpuTie(Tie::AnalogI2c),
            Seen::CpuTie(Tie::ClockGate),
            Seen::CpllGate,
            Seen::CpllActive,
            Seen::CalibrationStarted(CpuRoot::Xtal),
        ],
        "{seen:?}"
    );
    let [
        Seen::CalibrationStopped(settled),
        Seen::Update(root, dividers),
    ] = rest
    else {
        panic!("the calibration stops, then the wanted clock is applied: {seen:?}");
    };
    assert!(*settled >= WAITS.calibration_settle.bound(), "{settled:?}");
    assert_eq!((*root, *dividers), (ROOT, DIVIDERS));
}

#[test]
fn a_clock_already_as_wanted_is_kept_unwritten() {
    let clock = VirtualClock::new();
    let run = run(
        &clock,
        tree(&clock, Update::Completes, Calibration::Ends),
        Found::Wanted,
    );
    assert_eq!(run.answered, Ok(ClockStart::Kept));
    assert_eq!(run.writes(), 0);
    assert_eq!(run.seen(), []);
}

#[test]
fn every_difference_runs_the_one_set_up_from_the_reset_clock() {
    for found in [
        Found::Rom,
        Found::Loader,
        Found::OtherPair,
        Found::OtherRoot,
    ] {
        let clock = VirtualClock::new();
        let run = run(
            &clock,
            tree(&clock, Update::Completes, Calibration::Ends),
            found,
        );
        assert_eq!(run.answered, Ok(ClockStart::SetUp), "{found:?}");
        let seen = run.seen();
        assert_set_up(&seen);
        assert!(!seen.contains(&Seen::OtherTie), "{found:?}");
    }
}

#[test]
fn a_calibration_that_never_ends_is_a_named_timeout_on_the_crystal() {
    let clock = VirtualClock::new();
    let run = run(
        &clock,
        tree(&clock, Update::Completes, Calibration::NeverEnds),
        Found::Loader,
    );
    assert_eq!(
        run.answered,
        Err(CpuClockFailure::Wait(WaitFailure::TimedOut(
            "cpll-calibration"
        )))
    );
    // The CPU stays on the reset clock: no PLL feeds it, and the
    // calibration is left running.
    let seen = run.log.answers().seen();
    assert_eq!(seen.last(), Some(&Seen::CalibrationStarted(CpuRoot::Xtal)));
    assert_eq!(
        seen.iter()
            .filter(|seen| matches!(seen, Seen::Update(..)))
            .collect::<Vec<_>>(),
        [&Seen::Update(RESET_ROOT, RESET_DIVIDERS)]
    );
}

#[test]
fn an_update_that_never_ends_is_a_named_timeout_after_its_one_start() {
    let clock = VirtualClock::new();
    let run = run(
        &clock,
        tree(&clock, Update::NeverEnds, Calibration::Ends),
        Found::Loader,
    );
    assert_eq!(
        run.answered,
        Err(CpuClockFailure::Wait(WaitFailure::TimedOut("clock-update")))
    );
    assert_eq!(
        run.log.answers().seen().last(),
        Some(&Seen::Update(RESET_ROOT, RESET_DIVIDERS))
    );
}

#[test]
fn a_selector_that_does_not_read_back_is_a_readback_failure() {
    let clock = VirtualClock::new();
    let tree = ClockTree::new(
        &clock,
        0,
        Update::Completes,
        Calibration::Ends,
        Selector::StuckAtCrystal,
    );
    let run = run(&clock, tree, Found::Loader);
    assert_eq!(run.answered, Err(CpuClockFailure::Readback));
}

#[test]
fn an_update_starts_once_the_running_one_ends_and_never_over_it() {
    let clock = VirtualClock::new();
    let run = run(
        &clock,
        tree(&clock, Update::RunsFor(20), Calibration::Ends),
        Found::Loader,
    );
    assert_eq!(run.answered, Ok(ClockStart::SetUp));
    assert_set_up(&run.seen());
}

#[test]
fn an_update_that_never_lets_the_next_start_is_a_named_timeout_unstarted() {
    let clock = VirtualClock::new();
    let run = run(
        &clock,
        tree(&clock, Update::RunsFor(u32::MAX), Calibration::Ends),
        Found::Loader,
    );
    assert_eq!(
        run.answered,
        Err(CpuClockFailure::Wait(WaitFailure::TimedOut("clock-update")))
    );
    assert!(
        !run.log
            .answers()
            .seen()
            .iter()
            .any(|seen| matches!(seen, Seen::Update(..)))
    );
}

#[test]
fn the_boot_line_names_how_the_clock_started() {
    assert_eq!(ClockStart::Kept.word(), "kept");
    assert_eq!(ClockStart::SetUp.word(), "set-up");
}

#[test]
fn the_bootstrap_reports_each_failure_as_its_own() {
    assert_eq!(
        BootFailure::from(CpuClockFailure::Readback),
        BootFailure::Clock(ClockFailure::Readback)
    );
    let timed_out = WaitFailure::TimedOut("clock-update");
    assert_eq!(
        BootFailure::from(CpuClockFailure::Wait(timed_out)),
        BootFailure::Wait(timed_out)
    );
}
