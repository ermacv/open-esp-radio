//! The CPU clock's set-up over a journal of register accesses, its four
//! blocks answered by device models ([`model`]): what the hardware saw, in
//! order, and what the bring-up answered.

mod model;

use oer_soc_espressif_esp32s31_pac::instances;
use std::vec::Vec;

use oer_portable_machine_mmio::{Block, Instance, hook::Hooked};
use oer_portable_machine_model::{Access, Direction, JournalLog, Probe, host_idle::HostIdle};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, BusDividers, CpuRoot, Divider, MemDivider,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{CpllDivider, CpllDividers};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, CoreSupply, Plls};
use oer_soc_espressif_esp32s31_pac::{
    hp_alive_sys::HpAliveSysPllClock, hp_sys_clkrst::HpSysClkrstBootClock,
    hp_sys_clkrst::soc_clk_sel::RegSocClkSel, lp_aonclkrst::LpAonClkrstCpll, pmu::PmuActiveCkPower,
    pmu::PmuBootClock, pmu::PmuCoreSupply,
};
use oer_soc_espressif_esp32s31_testing_models::pll::CPU_PLL_CALIBRATED;
use oer_soc_espressif_family_boot::wait::{
    BootBudget, BootDeadline, BootWait, TICK, Tries, WaitFailure,
};

use super::{
    Back, ClockStart, ClockWaits, CpuClockDevices, CpuClockFailure, OnCrystal, bring_up, take_down,
};
use model::{ClockTree, PMU, Pair, Seen, Selector, Staged, Tie};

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
    cpu: Divider::by::<2>(),
    mem: MemDivider::Same,
    sys: Divider::by::<2>(),
    apb: Divider::by::<2>(),
};
const PAIR: CpllDividers = CpllDividers {
    feedback: U32::constant::<8>(),
    reference: U32::constant::<1>(),
};

/// What the hardware is to make of [`ROOT`] and [`DIVIDERS`]: the CPU at half of its PLL, the memory at the
/// CPU's rate, the system at half of it and the APB at half of the system's.
const WANTED: Staged = Staged {
    root: RegSocClkSel::Cpll,
    cpu: 2,
    mem: 1,
    sys: 2,
    apb: 2,
};
/// The clock of a power-on reset, 40, 20, 13.3 and 6.7 MHz.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/port/esp32s31/rtc_clk.c:159-182,535-540`.
const RESET: Staged = Staged {
    root: RegSocClkSel::Xtal,
    cpu: 1,
    mem: 2,
    sys: 3,
    apb: 2,
};
/// The pair of 320 MHz, 8 over 1.
const WANTED_PAIR: Pair = Pair {
    feedback: 8,
    reference: 1,
};

/// An update's length and a calibration's. The update's is a border: on the board it was over at the first look, 1.6 us
/// behind its store at the most.
///
/// SOURCE: HW_S31_CPU_PLL_CALIBRATION_20261230.
const UPDATE: HostIdle = HostIdle::AfterEachCommand(Duration::from_micros(2));
const CALIBRATION: HostIdle = HostIdle::AfterEachCommand(CPU_PLL_CALIBRATED);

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
    /// Every whole divider as wanted, the CPU's with a fraction beside.
    Fractional,
    /// Every word as wanted.
    Wanted,
}

/// One run of the bring-up over the models.
struct Run {
    log: JournalLog<ClockTree>,
    answered: Result<ClockStart, CpuClockFailure>,
    /// What the take-down behind it answered, and the bring-up behind that, where asked.
    again: Option<(
        Result<(), CpuClockFailure>,
        Result<ClockStart, CpuClockFailure>,
    )>,
}

/// What is asked behind the bring-up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Then {
    Nothing,
    /// The clock down, and brought up again.
    DownAndUp,
    /// On the crystal for the life of the guard, whose end loses so many calibrations.
    OnCrystal {
        lost: u32,
    },
}

impl Run {
    /// What the hardware saw.
    fn seen(&self) -> Vec<Seen> {
        self.log.answers().seen()
    }

    /// The bring-up's writes, in order.
    fn writes(&self) -> Vec<Access> {
        self.log
            .accesses()
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .collect()
    }

    /// The bring-up's first six writes are the PMU's active state: the analog I²C's power, the system
    /// clock's gate, the C channel and the bias on, then the supplies, the harts' and
    /// the LP system's: the vendor's code 26, driving regulators that are on. What it
    /// writes after them.
    fn after_the_active_state(&self) -> Vec<Access> {
        let writes = self.writes();
        let Some((state, rest)) = writes.split_first_chunk::<6>() else {
            panic!("the active state is written");
        };
        assert!(state.iter().all(|write| write.region == PMU));
        type Active<'p> = PmuActiveCkPower<Hooked<'p, Probe, instances::Pmu>>;
        type Supply<'p> = PmuCoreSupply<Hooked<'p, Probe, instances::Pmu>>;
        let stored = |by: fn(&Probe) -> bool| {
            assert_eq!(state.iter().find_map(|write| write.by(by)), Some(true));
        };
        stored(|at| {
            Active::new(Block::hooked(at))
                .read_hp_active_hp_ck_power()
                .hp_active_xpd_bb_i2c()
        });
        stored(|at| {
            Active::new(Block::hooked(at))
                .read_hp_active_sysclk()
                .hp_active_icg_sys_clock_en()
        });
        stored(|at| {
            Active::new(Block::hooked(at))
                .read_hp_active_hp_sys_cntl()
                .hp_active_c_channel()
        });
        stored(|at| {
            Active::new(Block::hooked(at))
                .read_hp_active_bias()
                .hp_active_xpd_bias()
        });
        stored(|at| {
            let harts = Supply::new(Block::hooked(at)).read_hp_active_hp_regulator0();
            harts.hp_active_hp_regulator_dbias().get() == 26
                && harts.dig_regulator0_dbias_sel()
                && harts.hp_active_hp_regulator_xpd()
        });
        stored(|at| {
            let lp = Supply::new(Block::hooked(at)).read_hp_sleep_lp_regulator0();
            lp.hp_sleep_lp_regulator_dbias().get() == 26 && lp.hp_sleep_lp_regulator_xpd()
        });
        rest.to_vec()
    }
}

/// An earlier stage's `change` of the block of `instance`, over a copy of its words.
fn earlier<I: Instance>(log: &JournalLog<ClockTree>, instance: I, change: impl FnOnce(&mut [u32])) {
    log.lend(instance, |block| {
        let mut image = block.image();
        change(&mut image);
        block.replace(&image);
    });
}

/// The clock as an earlier stage left it, `found`.
fn leave(log: &JournalLog<ClockTree>, found: Found) {
    let stage = |root, dividers| {
        earlier(log, instances::HpSysClkrst, |words| {
            let words = HpSysClkrstBootClock::host(words).expect("the copy holds the block");
            BootClocks::new(words).stage(root, dividers);
        });
    };
    let divide = |pair| {
        earlier(log, instances::LpAonClkrst, |words| {
            let words = LpAonClkrstCpll::host(words).expect("the copy holds the block");
            CpllDivider::new(words).set_dividers(pair);
        });
    };
    let other = CpllDividers {
        feedback: U32::constant::<15>(),
        reference: U32::constant::<2>(),
    };
    let slower = BusDividers {
        cpu: Divider::by::<4>(),
        ..DIVIDERS
    };
    match found {
        Found::Rom => {}
        Found::Loader => {
            stage(ROOT, slower);
            divide(PAIR);
        }
        Found::OtherPair => {
            stage(ROOT, DIVIDERS);
            divide(other);
        }
        Found::OtherRoot => {
            stage(CpuRoot::RcFast, DIVIDERS);
            divide(PAIR);
        }
        Found::Wanted => {
            stage(ROOT, DIVIDERS);
            divide(PAIR);
        }
        Found::Fractional => {
            stage(ROOT, DIVIDERS);
            divide(PAIR);
            earlier(log, instances::HpSysClkrst, |words| {
                HpSysClkrstBootClock::host(words)
                    .expect("the copy holds the block")
                    .modify_cpu_freq_ctrl0(|word| {
                        word.set_reg_cpu_clk_div_numerator(U32::constant::<1>());
                    });
            });
        }
    }
}

/// Leave the clock as `found`, then bring it up over
/// the models.
fn run(tree: ClockTree, found: Found) -> Run {
    run_then(tree, found, Then::Nothing)
}

fn run_then(tree: ClockTree, found: Found, then: Then) -> Run {
    let log = JournalLog::new(tree);
    leave(&log, found);
    let (answered, again) = {
        let log = &log;
        let mut clocks = BootClocks::new(HpSysClkrstBootClock::new(Block::hooked_at(
            log,
            instances::HpSysClkrst,
        )));
        let mut divider = CpllDivider::new(LpAonClkrstCpll::new(Block::hooked_at(
            log,
            instances::LpAonClkrst,
        )));
        let mut gates = PllGates::new(HpAliveSysPllClock::new(Block::hooked_at(
            log,
            instances::HpAliveSys,
        )));
        let mut power = BootPower::new(PmuBootClock::new(Block::hooked_at(log, instances::Pmu)));
        let mut active = ActivePower::<Plls, _>::new(PmuActiveCkPower::new(Block::hooked_at(
            log,
            instances::Pmu,
        )));
        let mut supply = CoreSupply::new(PmuCoreSupply::new(Block::hooked_at(log, instances::Pmu)));
        let ticking = log.read_time();
        let budget = BootBudget::below(Duration::from_millis(10), Duration::from_secs(9))
            .expect("below the watchdog");
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&ticking, budget);
        macro_rules! devices {
            () => {
                CpuClockDevices {
                    clocks: &mut clocks,
                    divider: &mut divider,
                    gates: &mut gates,
                    power: &mut power,
                    active: &mut active,
                    supply: &mut supply,
                }
            };
        }
        macro_rules! up {
            () => {
                bring_up(devices!(), ROOT, DIVIDERS, Some(PAIR), WAITS, &deadline)
            };
        }
        let answered = up!();
        let back = Back {
            root: ROOT,
            dividers: DIVIDERS,
            pll: Some(PAIR),
            tries: Tries {
                times: core::num::NonZeroU8::MIN.saturating_add(2),
                each: budget,
            },
        };
        let again = match then {
            Then::Nothing => None,
            Then::DownAndUp => {
                let down = take_down(devices!(), WAITS, &deadline);
                Some((down, up!()))
            }
            Then::OnCrystal { lost } => {
                let level = OnCrystal::of(devices!(), back, &ticking)
                    .unwrap_or_else(|not| panic!("on the crystal: {not:?}"));
                log.answers().calibration.loses(lost);
                Some((Ok(()), level.end().map(|()| ClockStart::SetUp)))
            }
        };
        (answered, again)
    };
    Run {
        log,
        answered,
        again,
    }
}

fn tree(update: HostIdle, calibration: HostIdle) -> ClockTree {
    ClockTree::new(update, calibration, Selector::Follows)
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
            Seen::Update(RESET),
            Seen::Pair(WANTED_PAIR),
            Seen::CpuTie(Tie::Power),
            Seen::CpuTie(Tie::AnalogI2c),
            Seen::CpuTie(Tie::ClockGate),
            Seen::CpllGate,
            Seen::CpllActive,
            Seen::CalibrationStarted(RegSocClkSel::Xtal),
        ],
        "{seen:?}"
    );
    let [Seen::CalibrationStopped(settled), Seen::Update(applied)] = rest else {
        panic!("the calibration stops, then the wanted clock is applied: {seen:?}");
    };
    assert!(*settled >= WAITS.calibration_settle.bound(), "{settled:?}");
    assert_eq!(*applied, WANTED);
}

/// The harts are on the crystal before the PLL loses anything, and what comes back is the first
/// set-up's, step for step.
#[test]
fn a_clock_taken_down_comes_back_as_the_first_time() {
    for (found, then) in [Found::Rom, Found::Loader]
        .into_iter()
        .flat_map(|found| [Then::DownAndUp, Then::OnCrystal { lost: 0 }].map(|then| (found, then)))
    {
        let run = run_then(tree(UPDATE, CALIBRATION), found, then);
        assert_eq!(run.again, Some((Ok(()), Ok(ClockStart::SetUp))));
        let seen = run.seen();
        let (first, rest) = seen.split_at(10);
        let (down, second) = rest.split_at(6);
        let xtal = Some(RegSocClkSel::Xtal);
        assert_set_up(first);
        assert_eq!(
            down,
            [
                Seen::Update(RESET),
                Seen::CpuUntied(Tie::ClockGate, xtal),
                Seen::CpuUntied(Tie::Power, xtal),
                Seen::CpuUntied(Tie::AnalogI2c, xtal),
                Seen::CpllGateShut,
                Seen::CpllReleased,
            ]
        );
        assert_set_up(second);
    }
}

/// A root that stays away from the crystal keeps its PLL.
#[test]
fn a_pll_that_the_harts_may_run_from_is_not_switched_off() {
    let tree = ClockTree::new(UPDATE, CALIBRATION, Selector::StuckAtPll);
    let run = run_then(tree, Found::Loader, Then::DownAndUp);
    assert_eq!(
        run.again.map(|(down, _)| down),
        Some(Err(CpuClockFailure::Readback))
    );
    assert!(
        !run.seen()
            .iter()
            .any(|seen| matches!(seen, Seen::CpuUntied(..) | Seen::CpllGateShut))
    );
}

#[test]
fn a_clock_already_as_wanted_is_kept_unwritten() {
    let run = run(tree(UPDATE, CALIBRATION), Found::Wanted);
    assert_eq!(run.answered, Ok(ClockStart::Kept));
    assert_eq!(run.after_the_active_state(), []);
    assert_eq!(run.seen(), []);
}

#[test]
fn every_difference_runs_the_one_set_up_from_the_reset_clock() {
    for found in [
        Found::Rom,
        Found::Loader,
        Found::OtherPair,
        Found::OtherRoot,
        Found::Fractional,
    ] {
        let run = run(tree(UPDATE, CALIBRATION), found);
        assert_eq!(run.answered, Ok(ClockStart::SetUp), "{found:?}");
        assert!(!run.after_the_active_state().is_empty(), "{found:?}");
        let seen = run.seen();
        assert_set_up(&seen);
        assert!(!seen.contains(&Seen::OtherTie), "{found:?}");
    }
}

/// The one hold stands between the calibration's start and its stop, which are writes of one
/// word; the polls round it stand by their reads alone.
#[test]
fn the_calibration_s_settle_is_held_before_its_stop() {
    let run = run(tree(UPDATE, CALIBRATION), Found::Loader);
    assert_eq!(run.answered, Ok(ClockStart::SetUp));
    let [(at, length)] = run.log.spun_at()[..] else {
        panic!("one hold: {:?}", run.log.spun_at());
    };
    let wait = WAITS.calibration_settle.bound().as_micros() + TICK.as_micros();
    assert_eq!(length.as_micros(), wait);
    let accesses = run.log.accesses();
    let (before, after) = accesses.split_at(at);
    let write = |access: &&Access| access.direction == Direction::Write;
    let started = before.iter().rfind(write).expect("the start");
    let stopped = after.iter().find(write).expect("the stop");
    assert_eq!(started.place(), stopped.place());
    assert!(!stopped.has_the_word_of(started));
}

#[test]
fn a_calibration_that_never_ends_is_a_named_timeout_on_the_crystal() {
    let run = run(tree(UPDATE, HostIdle::NeverAfterCommand), Found::Loader);
    assert_eq!(
        run.answered,
        Err(CpuClockFailure::Wait(WaitFailure::TimedOut(
            "cpll-calibration"
        )))
    );
    assert_eq!(run.log.spun_at(), [], "a poll is no hold");
    // The CPU stays on the reset clock: no PLL feeds it, and the
    // calibration is left running.
    let seen = run.log.answers().seen();
    assert_eq!(
        seen.last(),
        Some(&Seen::CalibrationStarted(RegSocClkSel::Xtal))
    );
    assert_eq!(
        seen.iter()
            .filter(|seen| matches!(seen, Seen::Update(..)))
            .collect::<Vec<_>>(),
        [&Seen::Update(RESET)]
    );
}

#[test]
fn an_update_that_never_ends_is_a_named_timeout_after_its_one_start() {
    let run = run(
        tree(HostIdle::NeverAfterCommand, CALIBRATION),
        Found::Loader,
    );
    assert_eq!(
        run.answered,
        Err(CpuClockFailure::Wait(WaitFailure::TimedOut("clock-update")))
    );
    assert_eq!(run.log.answers().seen().last(), Some(&Seen::Update(RESET)));
}

#[test]
fn a_selector_that_does_not_read_back_is_a_readback_failure() {
    let tree = ClockTree::new(UPDATE, CALIBRATION, Selector::StuckAtCrystal);
    let run = run(tree, Found::Loader);
    assert_eq!(run.answered, Err(CpuClockFailure::Readback));
}

#[test]
fn an_update_starts_once_the_running_one_ends_and_never_over_it() {
    let run = run(
        tree(UPDATE, CALIBRATION).under_an_update(HostIdle::After(Duration::from_micros(40))),
        Found::Loader,
    );
    assert_eq!(run.answered, Ok(ClockStart::SetUp));
    assert_set_up(&run.seen());
}

#[test]
fn an_update_that_never_lets_the_next_start_is_a_named_timeout_unstarted() {
    let run = run(
        tree(UPDATE, CALIBRATION).under_an_update(HostIdle::Never),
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

/// A PLL whose first calibration is lost is back at the second try; one that never calibrates is told after the last, the
/// harts on the crystal.
#[test]
fn a_cpu_pll_comes_back_at_a_later_try_or_is_told() {
    let run = run_then(
        tree(UPDATE, CALIBRATION),
        Found::Loader,
        Then::OnCrystal { lost: 1 },
    );
    assert_eq!(run.again, Some((Ok(()), Ok(ClockStart::SetUp))));
    let run = run_then(
        tree(UPDATE, CALIBRATION),
        Found::Loader,
        Then::OnCrystal { lost: 3 },
    );
    let Some((Ok(()), Err(CpuClockFailure::Wait(WaitFailure::TimedOut(_))))) = run.again else {
        panic!("told: {:?}", run.again);
    };
    assert!(!run.seen().iter().rev().take(2).any(|seen| matches!(
        seen,
        Seen::Update(staged) if staged.root != RegSocClkSel::Xtal
    )));
}
