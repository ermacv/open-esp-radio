//! The loop's start and its stop on the journal of register accesses: their order, their
//! settles, and a start that the boot's deadline ends half way.

use super::{AutomaticVoltage, Devices, LoopDistance, Waits, hold_baseband_pll, start};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Direction, Entry, EntryIndex, JournalLog, Probe, Unmarked};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, Trunk, VoltageMonitorClock};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, CoreSupply, Plls};
use oer_soc_espressif_esp32s31_ip_pvt_block::VoltageMonitor;
use oer_soc_espressif_esp32s31_knowledge::supply::CodeDistance;
use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_pac::{
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::{HpSysClkrstBootClock, HpSysClkrstPvt},
    pmu::{PmuActiveCkPower, PmuBootClock, PmuCoreSupply},
    pvt::PvtLoop,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_family_boot::wait::{
    Boot, BootBudget, BootDeadline, BootWait, TICK, WaitFailure,
};
use std::vec::Vec;

type Log = JournalLog<FromFacts, Unmarked>;

const fn wait(name: &'static str, micros: u64) -> BootWait {
    match BootWait::new(name, Duration::from_micros(micros)) {
        Ok(wait) => wait,
        Err(_) => panic!("a boot wait has a nonzero bound"),
    }
}

const WAITS: Waits = Waits {
    settle: wait("voltage-settle", 10),
    loop_start: wait("voltage-loop", 30),
    started: wait("voltage-started", 1_000),
};

/// What one write did, of what the order is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Did {
    /// The regulators follow the register, or the loop.
    Select(Drive),
    Gate(&'static str, bool),
    Loop(bool),
    Pump(bool),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Drive {
    Register,
    Loop,
}

/// The monitors' clocks, for a question.
fn clock(at: &Probe) -> HpSysClkrstPvt<Hooked<'_, Probe, instances::HpSysClkrst>> {
    HpSysClkrstPvt::new(Block::hooked_at(at, instances::HpSysClkrst))
}

/// The monitor's words, for a question.
fn monitor(at: &Probe) -> PvtLoop<Hooked<'_, Probe, instances::Pvt>> {
    PvtLoop::new(Block::hooked_at(at, instances::Pvt))
}

/// The changes of the switches that the writes make, in order, each with its place in the record.
fn placed(log: &Log) -> Vec<(EntryIndex, Did)> {
    let open = |gate| gate == ClockGate::Enabled;
    let mut placed = Vec::new();
    let mut tell = |changes: Vec<(EntryIndex, bool)>, did: fn(bool) -> Did| {
        placed.extend(changes.into_iter().map(|(at, on)| (at, did(on))));
    };
    tell(log.changes_of(select), |on| {
        Did::Select(if on { Drive::Register } else { Drive::Loop })
    });
    tell(
        log.changes_of(|at| open(clock(at).read_pvt0_ctrl0().reg_pvt0_sys_clk_en())),
        |on| Did::Gate("bus", on),
    );
    tell(
        log.changes_of(|at| open(clock(at).read_pvt0_ctrl0().reg_pvt0_clk_en())),
        |on| Did::Gate("function", on),
    );
    tell(
        log.changes_of(|at| {
            open(
                clock(at)
                    .read_pvt0_peri_ctrl0()
                    .reg_pvt0_peri_group3_clk_en(),
            )
        }),
        |on| Did::Gate("group", on),
    );
    tell(
        log.changes_of(|at| monitor(at).read_clk_cfg().monitor_clk_pvt_en()),
        |on| Did::Gate("monitors", on),
    );
    tell(
        log.changes_of(|at| monitor(at).read_dbias_timer().timer_en()),
        Did::Loop,
    );
    tell(
        log.changes_of(|at| monitor(at).read_pmup_drv_cfg().pump_en()),
        Did::Pump,
    );
    placed.sort_by_key(|(at, _)| *at);
    placed
}

/// Whether the register drives the regulators.
fn select(at: &Probe) -> bool {
    PmuCoreSupply::new(Block::hooked_at(at, instances::Pmu))
        .read_hp_active_hp_regulator0()
        .dig_regulator0_dbias_sel()
}

/// The changes alone.
fn told(log: &Log) -> Vec<Did> {
    placed(log).into_iter().map(|(_, did)| did).collect()
}

type Running<'a, 'log> = AutomaticVoltage<
    'a,
    Hooked<'log, Log, instances::Pmu>,
    Hooked<'log, Log, instances::Pvt>,
    Hooked<'log, Log, instances::HpSysClkrst>,
>;

/// Start the loop under a boot's budget of `budget` microseconds, and let it go: the journal
/// of all of it, and what the start answered.
fn run(budget: u64) -> (Log, Result<(), WaitFailure>) {
    run_to(budget, |_, running| drop(running))
}

/// The same, `end` ending the loop.
fn run_to(budget: u64, end: impl FnOnce(&Log, Running<'_, '_>)) -> (Log, Result<(), WaitFailure>) {
    let log = Log::new(FromFacts);
    log.begins_at_the_reset();
    let answered = {
        let log = &log;
        let mut supply = CoreSupply::new(PmuCoreSupply::new(Block::hooked_at(log, instances::Pmu)));
        let mut monitor = VoltageMonitor::new(PvtLoop::new(Block::hooked_at(log, instances::Pvt)));
        let mut clock = VoltageMonitorClock::new(HpSysClkrstPvt::new(Block::hooked_at(
            log,
            instances::HpSysClkrst,
        )));
        let (_trunk, mut shares) = hold_baseband_pll(
            BootClocks::new(HpSysClkrstBootClock::new(Block::hooked_at(
                log,
                instances::HpSysClkrst,
            ))),
            &mut BootPower::new(PmuBootClock::new(Block::hooked_at(log, instances::Pmu))),
            &mut PllGates::new(HpAliveSysPllClock::new(Block::hooked_at(
                log,
                instances::HpAliveSys,
            ))),
            &mut ActivePower::<Plls, _>::new(PmuActiveCkPower::new(Block::hooked_at(
                log,
                instances::Pmu,
            ))),
        );
        // As the CPU clock's set-up leaves it.
        supply.supply_harts();
        let time = log.read_time();
        let budget = BootBudget::below(Duration::from_micros(budget), Duration::from_secs(9))
            .expect("below the watchdog");
        let deadline = BootDeadline::<_, Boot>::start(&time, budget);
        start(
            Devices {
                supply: &mut supply,
                monitor: &mut monitor,
                clock: &mut clock,
            },
            &mut shares.voltage,
            LoopDistance::of(CodeDistance::Minus(U32::constant::<6>())),
            WAITS,
            &deadline,
        )
        .map(|running| end(log, running))
    };
    (log, answered)
}

/// The stop's switches, as every end makes them.
const STOP: [Did; 7] = [
    Did::Select(Drive::Register),
    Did::Pump(false),
    Did::Loop(false),
    Did::Gate("monitors", false),
    Did::Gate("group", false),
    Did::Gate("function", false),
    Did::Gate("bus", false),
];

const START: [Did; 7] = [
    Did::Select(Drive::Loop),
    Did::Gate("bus", true),
    Did::Gate("function", true),
    Did::Gate("group", true),
    Did::Gate("monitors", true),
    Did::Loop(true),
    Did::Pump(true),
];

#[test]
fn the_loop_starts_in_the_vendor_s_order_and_stops_with_the_register_first() {
    let (log, answered) = run(10_000);
    assert!(answered.is_ok());
    // The register drives from the reset on, and the CPU clock's set-up leaves it so.
    let told = told(&log);
    assert_eq!(told[..7], START);
    assert_eq!(told[7..], STOP);
}

/// Each settle is held at its own step, for its own length and the step of the clock that a hold
/// adds.
#[test]
fn each_settle_is_held_behind_its_step() {
    let (log, answered) = run(10_000);
    assert!(answered.is_ok());
    let placed = placed(&log);
    let last_before = |at: EntryIndex| placed.iter().rev().find(|(did, _)| *did < at);
    let held: Vec<_> = (0..)
        .map(EntryIndex::new)
        .zip(log.entries())
        .filter_map(|(at, entry)| match entry {
            Entry::Spun(length) => Some((last_before(at).map(|(_, did)| *did), length.as_micros())),
            _ => None,
        })
        .collect();
    let monitors = Some(Did::Gate("monitors", true));
    let expected = [
        (monitors, WAITS.settle),
        // The loop is set up, which switches nothing.
        (monitors, WAITS.settle),
        (Some(Did::Loop(true)), WAITS.loop_start),
        // The pump is set up.
        (Some(Did::Loop(true)), WAITS.settle),
        (Some(Did::Pump(true)), WAITS.started),
    ]
    .map(|(step, wait)| (step, (wait.bound().as_micros() + TICK.as_micros())));
    assert_eq!(held, expected);
}

/// A program that hands the chip on leaves the loop running and the regulators to it.
#[test]
fn a_hand_off_leaves_the_loop_running_and_writes_nothing() {
    let mut before = 0;
    let (log, answered) = run_to(10_000, |log, running| {
        before = log.accesses().len();
        running.hand_off();
    });
    assert!(answered.is_ok());
    assert_eq!(log.accesses().len(), before, "no access behind the start");
    assert_eq!(told(&log), START);
}

/// The next program has the guard of a loop that runs, and none where the register drives.
#[test]
fn a_loop_handed_over_is_stopped_by_the_next_program_s_guard() {
    let taken = |log: &Log| {
        let clocks = || HpSysClkrstBootClock::new(Block::hooked_at(log, instances::HpSysClkrst));
        let (_trunk, mut shares) = Trunk::handed_over(clocks());
        let mut supply = CoreSupply::new(PmuCoreSupply::new(Block::hooked_at(log, instances::Pmu)));
        let mut monitor = VoltageMonitor::new(PvtLoop::new(Block::hooked_at(log, instances::Pvt)));
        let mut clock = VoltageMonitorClock::new(HpSysClkrstPvt::new(Block::hooked_at(
            log,
            instances::HpSysClkrst,
        )));
        let before = log.accesses().len();
        let running = AutomaticVoltage::handed_over(
            Devices {
                supply: &mut supply,
                monitor: &mut monitor,
                clock: &mut clock,
            },
            &mut shares.voltage,
        );
        assert!(
            log.accesses()[before..]
                .iter()
                .all(|access| access.direction == Direction::Read)
        );
        running.is_some()
    };
    let (log, _) = run_to(10_000, |_, running| running.hand_off());
    assert!(taken(&log));
    let told = told(&log);
    assert_eq!((&told[..7], &told[7..]), (&START[..], &STOP[..]));
    assert!(!taken(&log), "the register drives behind the stop");
}

#[test]
fn a_reading_writes_nothing() {
    let (log, _) = run_to(10_000, |log, running| {
        let before = log.accesses().len();
        let _reading = running.read();
        let after = log.accesses();
        assert!(after.len() > before, "it reads the hardware");
        assert!(
            after[before..]
                .iter()
                .all(|access| access.direction == Direction::Read)
        );
        running.hand_off();
    });
    assert_eq!(told(&log), START);
}

/// The loop's code is copied while the register still drives.
#[test]
fn the_register_s_code_is_given_to_the_loop_before_the_loop_drives() {
    let (log, _) = run(10_000);
    let word = |log: &Log| {
        let entries = log.entries();
        let stores = log.writes_of(select);
        let stores = stores.into_iter().map(|(at, _)| entries[at.get()]);
        stores.collect::<Vec<_>>()
    };
    let expected = Log::new(FromFacts);
    expected.begins_at_the_reset();
    let mut supply = CoreSupply::new(PmuCoreSupply::new(Block::hooked_at(
        &expected,
        instances::Pmu,
    )));
    let mut part = PmuCoreSupply::new(Block::hooked_at(&expected, instances::Pmu));
    supply.supply_harts();
    // The pulse while the register drives, the hand-over, and the stop.
    part.trigger_hp_active_hp_regulator0_dig_dbias_init();
    part.modify_hp_active_hp_regulator0(|w| {
        w.clear_dig_regulator0_dbias_sel();
    });
    supply.supply_harts();
    assert_eq!(word(&log), word(&expected));
    // The register's code stands through all of it.
    let codes = log.writes_of(|at| {
        PmuCoreSupply::new(Block::hooked_at(at, instances::Pmu))
            .read_hp_active_hp_regulator0()
            .hp_active_hp_regulator_dbias()
            .get()
    });
    assert!(codes.len() == 4 && codes.iter().all(|(_, code)| *code == 26));
}

/// A deadline that ends the start at any of its settles leaves the block stopped and the
/// register driving.
#[test]
fn a_start_that_the_deadline_ends_is_taken_down() {
    for (budget, name, reached, held) in [
        // Each settle's end lies just past the budget; the clock moves one microsecond a
        // reading.
        (8, "voltage-settle", 5, 0),
        (18, "voltage-settle", 5, 1),
        (40, "voltage-loop", 6, 2),
        (60, "voltage-settle", 6, 3),
        (900, "voltage-started", 7, 4),
    ] {
        let (log, answered) = run(budget);
        assert_eq!(
            answered,
            Err(WaitFailure::DeadlineExceeded(name)),
            "{budget}"
        );
        // The settle that is refused is not begun.
        assert_eq!(log.spun_at().len(), held, "{budget}");
        let told = told(&log);
        assert_eq!(told[..reached], START[..reached], "{budget}");
        // What was not switched on is not switched off.
        let stopped: Vec<Did> = STOP
            .into_iter()
            .filter(|did| match did {
                Did::Loop(_) => reached >= 6,
                Did::Pump(_) => reached >= 7,
                _ => true,
            })
            .collect();
        assert_eq!(told[reached..], stopped, "{budget}");
    }
}

/// The record begins with the hold, and the hold is these writes in this order: the baseband
/// PLL's ties, its 480 MHz gate, its power in the active state, and last the gate of its reference. So the
/// reference opens behind the PLL, and who runs from it starts behind both.
#[test]
fn the_baseband_pll_is_held_before_its_reference_opens_and_before_who_runs_from_it() {
    let (log, _) = run(10_000);
    let expected = Log::new(FromFacts);
    expected.begins_at_the_reset();
    let mut ties = PmuBootClock::new(Block::hooked_at(&expected, instances::Pmu));
    ties.trigger_imm_hp_ck_power_1_tie_high_xpd_bbpll();
    ties.trigger_imm_hp_ck_power_1_tie_high_xpd_bbpll_i2c();
    ties.trigger_imm_hp_ck_power_1_tie_high_global_bbpll_icg();
    HpAliveSysPllClock::new(Block::hooked_at(&expected, instances::HpAliveSys)).modify_hp_clk_ctrl(
        |w| {
            w.set_hp_spll_480m_clk_en();
        },
    );
    PmuActiveCkPower::new(Block::hooked_at(&expected, instances::Pmu))
        .modify_hp_active_hp_ck_power(|w| {
            w.set_hp_active_xpd_bbpll().set_hp_active_xpd_bbpll_i2c();
        });
    HpSysClkrstBootClock::new(Block::hooked_at(&expected, instances::HpSysClkrst))
        .modify_ref_160m_ctrl0(|w| {
            w.set_reg_ref_160m_clk_en(ClockGate::Enabled);
        });
    let writes = |log: &Log| {
        let accesses = log.accesses().into_iter();
        let writes = accesses.filter(|access| access.direction == Direction::Write);
        writes.collect::<Vec<_>>()
    };
    let hold = writes(&expected);
    assert_eq!(writes(&log)[..hold.len()], hold);
    let opened = log.writes_of(|at| {
        HpSysClkrstBootClock::new(Block::hooked_at(at, instances::HpSysClkrst))
            .read_ref_160m_ctrl0()
            .reg_ref_160m_clk_en()
    });
    let [(opened, ClockGate::Enabled)] = opened[..] else {
        panic!("the reference is opened once: {opened:?}");
    };
    assert!(
        opened < placed(&log)[0].0,
        "the loop starts behind the hold"
    );
}
