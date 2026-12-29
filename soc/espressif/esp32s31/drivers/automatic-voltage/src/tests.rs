//! The loop's start and its stop on the journal of register accesses: their order, their
//! settles, and a start that the boot's deadline ends half way.

use super::{AutomaticVoltage, Devices, LoopDistance, Waits, hold_baseband_pll, start};
use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Direction, JournalLog, Region, Unmarked};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{BootClocks, VoltageMonitorClock};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, CoreSupply, Plls};
use oer_soc_espressif_esp32s31_ip_pvt_block::VoltageMonitor;
use oer_soc_espressif_esp32s31_knowledge::supply::CodeDistance;
use oer_soc_espressif_esp32s31_pac::instances;
use oer_soc_espressif_esp32s31_pac::{
    hp_alive_sys::HpAliveSysPllClock,
    hp_sys_clkrst::{HpSysClkrstBootClock, HpSysClkrstPvt},
    pmu::{PmuActiveCkPower, PmuBootClock, PmuCoreSupply},
    pvt::PvtLoop,
};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::regions;
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline, BootWait, TICK, WaitFailure};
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

/// A switch: its region, its word's offset, its bit, and what its change is.
type Switch = (Region, u32, u32, fn(bool) -> Did);

/// The changes of the switches that the writes make, in order.
fn told(log: &Log) -> Vec<Did> {
    told_by(log, usize::MAX)
}

/// The same of the first `count` accesses.
fn told_by(log: &Log, count: usize) -> Vec<Did> {
    let mut words = std::collections::BTreeMap::new();
    let mut told = Vec::new();
    // The switches by region, offset and bit.
    let switches: [Switch; 7] = [
        (regions::pmu::REGION, 0x34, 14, |on| {
            Did::Select(if on { Drive::Register } else { Drive::Loop })
        }),
        (regions::hp_sys_clkrst::REGION, 0x50, 0, |on| {
            Did::Gate("bus", on)
        }),
        (regions::hp_sys_clkrst::REGION, 0x50, 11, |on| {
            Did::Gate("function", on)
        }),
        (regions::hp_sys_clkrst::REGION, 0x54, 6, |on| {
            Did::Gate("group", on)
        }),
        (regions::pvt::REGION, 0x30, 8, |on| {
            Did::Gate("monitors", on)
        }),
        (regions::pvt::REGION, 0x64, 31, Did::Loop),
        (regions::pvt::REGION, 0x28, 9, Did::Pump),
    ];
    for access in log.accesses().into_iter().take(count) {
        for (region, offset, bit, did) in switches {
            if access.region == region && access.offset.get() == offset {
                let on = access.value >> bit & 1 == 1;
                let before = words.insert((region.name(), offset, bit), on);
                if access.direction == Direction::Write && before != Some(on) {
                    told.push(did(on));
                }
            }
        }
    }
    told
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
    let answered = {
        let log = &log;
        let mut supply = CoreSupply::new(PmuCoreSupply::new(Block::hooked_at(log, instances::Pmu)));
        let mut monitor = VoltageMonitor::new(PvtLoop::new(Block::hooked_at(log, instances::Pvt)));
        let mut clock = VoltageMonitorClock::new(HpSysClkrstPvt::new(Block::hooked_at(
            log,
            instances::HpSysClkrst,
        )));
        let (_trunk, shares) = hold_baseband_pll(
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
        let deadline = BootDeadline::start(&time, budget);
        start(
            Devices {
                supply: &mut supply,
                monitor: &mut monitor,
                clock: &mut clock,
            },
            shares.voltage,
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
    let held: Vec<_> = log
        .spun_at()
        .into_iter()
        .map(|(at, length)| (told_by(&log, at).last().copied(), length.as_micros()))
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
    let writes: Vec<u32> = log
        .accesses()
        .iter()
        .filter(|access| {
            access.region == regions::pmu::REGION
                && access.offset.get() == 0x34
                && access.direction == Direction::Write
        })
        .map(|access| access.value)
        .collect();
    // The select's bit and the pulse's, of the supply, the pulse, the hand-over and the stop.
    let seen: Vec<(bool, bool)> = writes
        .iter()
        .map(|word| (word >> 14 & 1 == 1, word >> 3 & 1 == 1))
        .collect();
    assert_eq!(
        seen,
        [(true, false), (true, true), (false, false), (true, false)]
    );
    // The register's code, 26, stands through all of it.
    assert!(writes.iter().all(|word| word >> 27 == 26));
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

#[test]
fn the_baseband_pll_is_held_by_its_ties_its_gate_and_the_active_state() {
    let (log, _) = run(10_000);
    let written = |region, offset| {
        log.accesses()
            .iter()
            .filter(|access| {
                access.region == region
                    && access.offset.get() == offset
                    && access.direction == Direction::Write
            })
            .map(|access| access.value)
            .collect::<Vec<_>>()
    };
    // Lane 1 of the power's, the analog bus's and the gate's high ties.
    assert_eq!(
        written(regions::pmu::REGION, 0xf4),
        [1 << 28, 1 << 24, 1 << 20]
    );
    let at_reset = |region, offset| {
        let facts = oer_soc_espressif_esp32s31_testing_models::facts::of(region).expect("a block");
        facts.at_reset(oer_portable_values_address_space::Offset::new(offset))
    };
    assert_eq!(
        written(regions::hp_alive_sys::REGION, 0),
        [at_reset(regions::hp_alive_sys::REGION, 0) | 1 << 30]
    );
    assert_eq!(
        written(regions::pmu::REGION, 0x1c),
        [at_reset(regions::pmu::REGION, 0x1c) | 1 << 28 | 1 << 24]
    );
}

/// The PLL is held before its reference opens, and the reference is open before a share is out: its
/// gate is the hold's last write, and the loop starts behind it.
#[test]
fn the_reference_opens_behind_the_pll_and_before_who_runs_from_it() {
    let (log, _) = run(10_000);
    let writes: Vec<(Region, u32, u32)> = log
        .accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| (access.region, access.offset.get(), access.value))
        .collect();
    let reference: Vec<usize> = writes
        .iter()
        .enumerate()
        .filter(|(_, (region, offset, _))| {
            *region == regions::hp_sys_clkrst::REGION && *offset == 0x180
        })
        .map(|(at, _)| at)
        .collect();
    let [at] = reference[..] else {
        panic!("the reference is written once: {reference:?}");
    };
    // The gate beside the divider that the reset leaves.
    assert_eq!(writes[at].2, 0x102);
    // The hold's five writes before it are the PMU's and the 480 MHz gate's.
    assert!(writes[..at].iter().all(|(region, ..)| {
        [regions::pmu::REGION, regions::hp_alive_sys::REGION].contains(region)
    }));
    assert!(
        writes[at + 1..].iter().any(|(region, offset, _)| *region
            == regions::hp_sys_clkrst::REGION
            && *offset == 0x50)
    );
}
