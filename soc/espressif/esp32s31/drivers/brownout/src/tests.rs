//! The policy on the journal of register accesses: the detector's words
//! and the analog bus over the master's model. The order of its writes,
//! the threshold's byte, each wait's own bound, a threshold that does not
//! end before the event is armed, and the boot's deadline.

use oer_portable_machine_mmio::Block;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{
    Access, Direction, Entry, JournalLog, RunDuration, RunInstant, Unmarked,
};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::AnalogBus;
use oer_soc_espressif_esp32s31_pac::{
    analog_i2c::{Address, Host},
    i2c_ana_mst::{I2cAnaMst, dictionaries::ReadWrite},
    i2c_ana_mst_mem::PhyI2cCommandRam,
    lp_ana::LpAnaBrownout,
};
use oer_soc_espressif_esp32s31_testing_models::{
    analog_bus::{AnalogAsWritten, AnalogMaster, Command, HostScript, OnTheBus, bus_view},
    regions,
};
use oer_soc_espressif_family_boot::wait::{BootBudget, BootDeadline};
use std::vec::Vec;

use super::*;

/// The byte an analog read is answered with before any write.
const ANSWERED: u8 = 0b1010_0101;

/// The bootstrap's profile: mode 0 with the system reset, flash and RF
/// power-down, waits 2 and 0x3ff, a 1 ms bound a wait; the level about
/// 2.4 V, code 7.
const PROFILE: Profile = Profile {
    settings: SETTINGS,
    level: Level::Mv2400,
    threshold_wait: match BootWait::new("bod-threshold", Duration::from_millis(1)) {
        Ok(wait) => wait,
        Err(_) => panic!("nonzero threshold bound"),
    },
};

/// The boot's budget of the tests: ten milliseconds under a nine-second
/// watchdog.
fn budget() -> BootBudget {
    BootBudget::below(Duration::from_millis(10), Duration::from_secs(9))
        .expect("the budget lies below the watchdog")
}

type Log = JournalLog<AnalogMaster<AnalogAsWritten>, Unmarked>;

/// The policy's run on a journal whose master's hosts idle as `idle`
/// says, every other word read as written, the boot's deadline started
/// `spent` before the run.
fn run(idle: HostIdle, spent: Duration) -> (Log, Result<(), Fault<WaitFailure>>) {
    run_profile(&PROFILE, idle, spent)
}

/// [`run`] of `profile`.
fn run_profile(
    profile: &Profile,
    idle: HostIdle,
    spent: Duration,
) -> (Log, Result<(), Fault<WaitFailure>>) {
    let mut log = JournalLog::new(AnalogMaster::new(
        HostScript::Idle(idle),
        AnalogAsWritten::new(ANSWERED),
    ));
    let detector = log.block(regions::lp_ana_peri::REGION, 0);
    let master = log.block(regions::i2c_ana_mst::REGION, 0);
    let memory = log.block(regions::i2c_ana_mst_mem::REGION, 0);
    let outcome = {
        let log = &log;
        let (Ok(detector), Ok(master), Ok(memory)) = (
            Block::hooked(log, detector),
            Block::hooked(log, master),
            Block::hooked(log, memory),
        ) else {
            panic!("the memories hold their blocks");
        };
        let mut detector = BrownoutDetector::new(LpAnaBrownout::new(detector));
        let mut bus = AnalogBus::new(I2cAnaMst::new(master), PhyI2cCommandRam::new(memory));
        let clock = log.read_time();
        let deadline =
            BootDeadline::<_, oer_soc_espressif_family_boot::wait::Boot>::start(&clock, budget());
        log.time()
            .advance(RunDuration::from_micros(spent.as_micros()));
        apply(&mut detector, bus.master(), profile, &deadline)
    };
    (log, outcome)
}

/// The detector's words as the run left them.
fn detector_words(log: &Log) -> Vec<u32> {
    log.memories()
        .into_iter()
        .find_map(|(region, words)| (region == regions::lp_ana_peri::REGION).then_some(words))
        .expect("the run placed the detector")
}

/// Whether the run left mode 0's event armed.
fn armed(log: &Log) -> bool {
    let mut words = detector_words(log);
    LpAnaBrownout::host(&mut words)
        .expect("memory holds the part")
        .read_bod_mode0_cntl()
        .bod_mode0_intr_ena()
}

/// The bus's commands of `log`, in order.
fn commands(log: &Log) -> Vec<Command> {
    bus_view(&log.entries())
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            Entry::Mark(OnTheBus::Command(command)) => Some(command),
            _ => None,
        })
        .collect()
}

#[test]
fn the_series_then_the_threshold_then_the_enable_and_nothing_read_back() {
    let (log, outcome) = run(HostIdle::AtFirstRead, Duration::ZERO);
    assert_eq!(outcome, Ok(()));
    let accesses = log.accesses();
    let is_detector =
        |access: &oer_portable_machine_model::Access| access.region == regions::lp_ana_peri::REGION;
    let is_bus =
        |access: &oer_portable_machine_model::Access| access.region == regions::i2c_ana_mst::REGION;
    let (Some(first_bus), Some(last_bus), Some(last_detector)) = (
        accesses.iter().position(is_bus),
        accesses.iter().rposition(is_bus),
        accesses.iter().rposition(is_detector),
    ) else {
        panic!("the policy reached the detector and the bus");
    };
    // Every access to the detector but the enable's comes before the bus's
    // first; the enable's read and write come after its last.
    let after_bus: Vec<_> = accesses[last_bus..]
        .iter()
        .filter(|access| is_detector(access))
        .map(|access| access.direction)
        .collect();
    assert_eq!(after_bus, [Direction::Read, Direction::Write]);
    assert!(
        accesses[..first_bus]
            .iter()
            .filter(|access| is_detector(access))
            .count()
            > 2
    );
    assert_eq!(accesses[last_detector].direction, Direction::Write);
    assert!(armed(&log));
    let mut words = detector_words(&log);
    let view = LpAnaBrownout::host(&mut words).expect("memory holds the part");
    let mode0 = view.read_bod_mode0_cntl();
    assert_eq!(
        (
            mode0.bod_mode0_intr_wait(),
            mode0.bod_mode0_reset_wait(),
            mode0.bod_mode0_close_flash_ena(),
            mode0.bod_mode0_pd_rf_ena(),
            mode0.bod_mode0_reset_ena(),
            mode0.bod_mode0_reset_sel(),
        ),
        (
            PROFILE.settings.interrupt_wait,
            PROFILE.settings.reset_wait,
            FlashAction::FlashSuspended,
            RfAction::RfPoweredDown,
            ResetAction::Reset,
            ResetLevel::System
        )
    );
    assert!(!view.read_fib_enable().bod_mode1_fib());
    assert!(!view.read_bod_mode1_cntl().bod_mode1_reset_ena());
}

#[test]
fn the_threshold_writes_the_level_over_the_byte_it_read_on_host_one() {
    // The level 7 in bits 2..0 of ULP_BOD's register 5: the byte read,
    // 0b1010_0101, written back as 0b1010_0111, both on ULP_BOD's host.
    let byte = Address::new(0x61, 5);
    let (log, outcome) = run(HostIdle::AtFirstRead, Duration::ZERO);
    assert_eq!(outcome, Ok(()));
    assert_eq!(
        commands(&log),
        [
            Command {
                host: Host::Host1,
                direction: ReadWrite::Read,
                address: byte,
                byte: ANSWERED,
            },
            Command {
                host: Host::Host1,
                direction: ReadWrite::Write,
                address: byte,
                byte: 0b1010_0111,
            },
        ]
    );
    assert_eq!(log.answers().space().byte(byte), Some(0b1010_0111));
}

#[test]
fn the_profile_s_level_is_the_code_written() {
    // About 3.14 V, `ESP_BROWNOUT_DET_LVL_SEL_2`: code 2 in bits 2..0 of
    // the byte read, 0b1010_0101, written back as 0b1010_0010.
    let byte = Address::new(0x61, 5);
    let profile = Profile {
        level: Level::Mv3140,
        ..PROFILE
    };
    let (log, outcome) = run_profile(&profile, HostIdle::AtFirstRead, Duration::ZERO);
    assert_eq!(outcome, Ok(()));
    assert_eq!(log.answers().space().byte(byte), Some(0b1010_0010));
}

#[test]
fn each_wait_of_the_threshold_has_its_own_bound() {
    // Each command keeps its host busy 700 of the wait's 1 000 µs: the
    // write's waits together outlast one bound, and the write ends.
    let (log, outcome) = run(
        HostIdle::AfterEachCommand(Duration::from_micros(700)),
        Duration::ZERO,
    );
    assert_eq!(outcome, Ok(()));
    assert!(log.time().now() > RunInstant::from_micros(1_000));
    assert!(armed(&log));
    // A command that keeps its host busy past the bound ends its wait
    // there, by name, and the event is not armed.
    let (log, outcome) = run(
        HostIdle::AfterEachCommand(Duration::from_micros(1_100)),
        Duration::ZERO,
    );
    assert_eq!(
        outcome.map_err(|fault| fault.exhausted),
        Err(WaitFailure::TimedOut("bod-threshold"))
    );
    assert!(!armed(&log));
}

#[test]
fn a_host_that_never_idles_times_out_before_the_event_is_armed() {
    let (log, outcome) = run(HostIdle::Never, Duration::ZERO);
    assert_eq!(
        outcome,
        Err(Fault {
            address: Address::new(0x61, 5),
            exhausted: WaitFailure::TimedOut("bod-threshold"),
        })
    );
    assert!(!armed(&log));
    // The read's command was published and never completed: no write.
    assert!(
        commands(&log)
            .iter()
            .all(|command| command.direction == ReadWrite::Read)
    );
}

#[test]
fn the_boot_s_deadline_ends_the_threshold_by_its_wait_s_name() {
    // Each wait within its own bound, the boot's deadline passed between
    // them: the write ends at the deadline.
    let left = Duration::from_micros(1_000);
    let spent = budget()
        .duration()
        .checked_sub(left)
        .expect("the budget is longer than a threshold wait");
    let (log, outcome) = run(
        HostIdle::AfterEachCommand(Duration::from_micros(700)),
        spent,
    );
    assert_eq!(
        outcome.map_err(|fault| fault.exhausted),
        Err(WaitFailure::DeadlineExceeded("bod-threshold"))
    );
    assert!(!armed(&log));
    // A deadline already spent ends the first wait.
    let (log, outcome) = run(HostIdle::Never, budget().duration());
    assert_eq!(
        outcome.map_err(|fault| fault.exhausted),
        Err(WaitFailure::DeadlineExceeded("bod-threshold"))
    );
    assert!(!armed(&log));
}

/// What `drive` does to a detector whose words the bootstrap left, but for the reset's own bits:
/// `before` changes them first. The journal, and the accesses of `drive` alone.
fn driven(
    before: impl FnOnce(&mut LpAnaBrownout<At<'_>>),
    drive: impl FnOnce(BrownoutDetector<At<'_>>),
) -> (Log, Vec<Access>) {
    let mut log = JournalLog::new(AnalogMaster::new(
        HostScript::Idle(HostIdle::AtFirstRead),
        AnalogAsWritten::new(ANSWERED),
    ));
    let memory = log.block(regions::lp_ana_peri::REGION, 0);
    let begun = {
        let part = || LpAnaBrownout::new(Block::hooked(&log, memory).expect("the detector's"));
        let mut detector = BrownoutDetector::new(part());
        detector.configure_mode0(SETTINGS);
        detector.enable_event();
        before(&mut part());
        let begun = log.accesses().len();
        drive(BrownoutDetector::new(part()));
        begun
    };
    let driven = log.accesses().split_off(begun);
    (log, driven)
}

type At<'l> = oer_portable_machine_mmio::hook::Hooked<'l, Log>;

/// A detector as the bootstrap left it is taken by reads alone.
#[test]
fn a_detector_that_stands_as_wanted_is_taken_without_a_write() {
    let (_, accesses) = driven(
        |_| {},
        |detector| {
            assert_eq!(
                taken(&mut BrownoutOn::handed_over(detector)),
                Found::AsWanted
            );
        },
    );
    assert!(!accesses.is_empty());
    assert!(
        accesses
            .iter()
            .all(|access| access.direction == Direction::Read)
    );
}

/// Any word that differs has all of them written anew, the event's enable last, and the threshold's
/// bus is left alone.
#[test]
fn a_detector_that_differs_is_set_up_anew_and_armed_last() {
    let changes: [fn(&mut LpAnaBrownout<At<'_>>); 5] = [
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_reset_ena(ResetAction::NoReset);
            })
        },
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.clear_bod_mode0_intr_ena();
            })
        },
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_cnt_clr();
            })
        },
        |part| {
            part.modify_fib_enable(|w| {
                w.set_bod_mode1_fib();
            })
        },
        |part| {
            part.modify_bod_mode1_cntl(|w| {
                w.set_bod_mode1_reset_ena();
            })
        },
    ];
    for change in changes {
        let (log, accesses) = driven(change, |detector| {
            let mut running = BrownoutOn::handed_over(detector);
            assert_eq!(taken(&mut running), Found::Differs);
            assert_eq!(running.detector().found(SETTINGS), Found::AsWanted);
        });
        assert!(commands(&log).is_empty());
        assert!(armed(&log));
        let writes: Vec<_> = accesses
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .collect();
        let (_, set_up) = driven(|_| {}, |mut detector| detector.configure_mode0(SETTINGS));
        let without_the_enable = set_up
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .count();
        assert_eq!(
            writes.len(),
            without_the_enable + 1,
            "the enable is one more, and last"
        );
    }
}

/// The switch-off against `esp_brownout_disable`. **The vendor's steps are read and not run**: the
/// function is in ESP-IDF's source alone, and no pinned archive and no ROM has its bytes, so the
/// comparison with the vendor cannot run it. They are written here from the source, by the PAC's
/// fields, each the read and the write that its bit field compiles to.
///
/// One step of the vendor's is not ours: `brownout_ll_set_threshold(0)`, over the analog bus, which
/// is the PHY's in a running program.
///
/// SOURCE: ESP-IDF 4d59230d `esp_brownout_disable` (`components/esp_hw_support/power_supply/
/// brownout.c`, without `CONFIG_ESP_BROWNOUT_USE_INTR`), `brownout_hal_config`
/// (`components/esp_hal_pmu/brownout_hal.c`), and
/// `components/esp_hal_pmu/esp32s31/include/hal/brownout_ll.h`.
#[test]
fn the_switch_off_is_the_vendor_s_but_for_the_threshold() {
    let (_, switched) = driven(
        |_| {},
        |detector| {
            let detector = off(BrownoutOn::handed_over(detector));
            assert_eq!(detector.mode0(), OFF);
            assert!(!detector.armed());
        },
    );
    let (vendor, _) = driven(|_| {}, |_| {});
    let begun = vendor.accesses().len();
    let memory = vendor
        .block_at(regions::lp_ana_peri::REGION.base())
        .expect("the detector's")
        .0;
    let mut part = LpAnaBrownout::new(Block::hooked(&vendor, memory).expect("the detector's"));
    // brownout_ll_ana_reset_enable(false)
    part.modify_fib_enable(|w| {
        w.clear_bod_mode1_fib();
    });
    part.modify_bod_mode1_cntl(|w| {
        w.clear_bod_mode1_reset_ena();
    });
    let mode0: [fn(&mut LpAnaBrownout<At<'_>>); 9] = [
        // brownout_ll_set_intr_wait_cycles(2)
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_intr_wait(U32::constant::<2>());
            })
        },
        // brownout_ll_enable_flash_suspend(false)
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_close_flash_ena(FlashAction::FlashLeftOn);
            })
        },
        // brownout_ll_enable_rf_power_down(false)
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_pd_rf_ena(RfAction::RfLeftOn);
            })
        },
        // brownout_ll_clear_count()
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_cnt_clr();
            })
        },
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.clear_bod_mode0_cnt_clr();
            })
        },
        // brownout_ll_reset_config(false, 0x3ff, BROWNOUT_RESET_LEVEL_SYSTEM)
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_reset_wait(U32::constant::<0x3ff>());
            })
        },
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_reset_ena(ResetAction::NoReset);
            })
        },
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.set_bod_mode0_reset_sel(ResetLevel::System);
            })
        },
        // Here brownout_ll_set_threshold(0), which is not ours; then
        // brownout_ll_bod_enable(false).
        |part| {
            part.modify_bod_mode0_cntl(|w| {
                w.clear_bod_mode0_intr_ena();
            })
        },
    ];
    for step in mode0 {
        step(&mut part);
    }
    // Behind the switch-off the test reads what it left.
    let vendor = vendor.accesses().split_off(begun);
    assert_eq!(switched[..vendor.len()], vendor[..]);
    assert!(
        switched[vendor.len()..]
            .iter()
            .all(|access| access.direction == Direction::Read)
    );
}

/// Off and on again leaves the words that the bootstrap left.
#[test]
fn a_detector_that_is_switched_on_again_stands_as_at_the_start() {
    let (log, _) = driven(
        |_| {},
        |detector| {
            let again = on(off(BrownoutOn::handed_over(detector)));
            assert_eq!(again.detector().found(SETTINGS), Found::AsWanted);
        },
    );
    assert!(commands(&log).is_empty());
}
