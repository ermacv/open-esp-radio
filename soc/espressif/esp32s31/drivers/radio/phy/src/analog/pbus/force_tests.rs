//! PBUS's force test on the journal of register accesses, over the PBUS and modem models: its
//! endings, its observations and its accesses against the accessors with literal values; the two
//! procedures of the bus's modes.

use oer_ip_espressif_fe_block::registers::{
    mode::WorkModeEnable, pbus_command::DebugModeEnable, status_clock_force,
};
use oer_ip_espressif_fe_model::pbus::{PbusScript, Published};
use oer_portable_machine_model::{
    AsWritten, JournalLog, Unmarked, compare_runs, host_idle::HostIdle, offset,
};
use oer_portable_time_contracts_settle::{Ask, Settle, SettleCounter, SettleLimit, Unsettled};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_hal::{
    radio::{
        domain::{PhyHardware, WithCalibration},
        phy::{
            pbus,
            registers::journal::{JournalPlacement, RadioMemories, with_hardware},
        },
    },
    types::PhyWifiEnable,
};
use oer_soc_espressif_esp32s31_testing_models::{
    counter::Jumping,
    phy::{devices::PhyDevices, modem::WifiBaseband},
    regions,
};

use super::force_test;
use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
};

/// The tests' wait: its bound.
const BOUND: Duration = Duration::from_micros(20);

/// When a wait's last read falls after its command, on the journal's time:
/// the command's write and the wait's first sample take no time, each
/// sample one microsecond, the first read follows the second sample, and
/// the read after the sample that sees the bound is the last: a
/// microsecond past the bound.
const LAST_READ: Duration = Duration::from_micros(BOUND.as_micros() + 1);

/// The reads of a wait that runs out, derived from its bound: one a
/// microsecond, from two microseconds after its command to its last read.
const OBSERVATIONS: usize = (LAST_READ.as_micros() - 1) as usize;

fn settle<K: SettleCounter>(counter: &K) -> Settle<'_, K> {
    const LIMIT: SettleLimit = match SettleLimit::new(BOUND) {
        Some(limit) => limit,
        None => panic!("the test wait is within the settle bound"),
    };
    Settle::new(LIMIT, counter)
}

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>, WithCalibration>;

/// The models: PBUS as `script` says, the Wi-Fi baseband as `baseband`.
fn devices(script: PbusScript, baseband: WifiBaseband) -> Devices {
    PhyDevices::new(script, baseband, AsWritten)
}

/// Run `run` on a PHY over `log`, lent the run's time, and what it
/// returned.
fn on_journal<R>(
    log: &mut JournalLog<Devices>,
    run: impl FnOnce(&mut Hardware<'_, '_>, &JournalLog<Devices>) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    with_hardware(log, memories, |hardware| run(hardware, log))
        .expect("each memory holds its block's window")
}

/// `operation` and `expected`, each on a journal of its own over fresh
/// models of `script` and `baseband`, make the same accesses in the same
/// order.
fn same_accesses(
    script: PbusScript,
    baseband: WifiBaseband,
    operation: impl FnOnce(&mut Hardware<'_, '_>, &JournalLog<Devices>),
    expected: impl FnOnce(&mut Hardware<'_, '_>, &JournalLog<Devices>),
) {
    let difference = compare_runs(
        || devices(script, baseband),
        |log| on_journal(log, operation),
        |log| on_journal(log, expected),
    );
    assert_eq!(difference, None);
}

/// Every point the bus names, each with values up to one wider than the
/// value field, whose high bits take the path.
fn commands() -> impl Iterator<Item = ForceTest> {
    let selectors = [
        Selector::Rfrx,
        Selector::Bb,
        Selector::DcoA,
        Selector::DcoB,
        Selector::RftxA,
        Selector::RftxB,
    ];
    selectors.into_iter().flat_map(|selector| {
        [PbusPath::First, PbusPath::Second]
            .into_iter()
            .flat_map(move |path| {
                [0, 0x100, 0x1ff, 0xfe42]
                    .map(|value| ForceTest::new(PbusPoint::new(selector, path), value))
            })
    })
}

#[test]
fn a_force_test_ends_done_or_with_its_command_and_its_exhaustion() {
    for (idle, command) in
        HostIdle::every_for(BOUND).flat_map(|idle| commands().map(move |command| (idle, command)))
    {
        let mut log = JournalLog::new(devices(PbusScript::Idle(idle), WifiBaseband::Enabled));
        let forced = on_journal(&mut log, |hardware, counter| {
            force_test(hardware, command, settle(counter))
        });
        let pbus = &log.answers().fe.pbus;
        assert_eq!(pbus.commands(), 1, "{idle:?}");
        // A value of the field's nine bits is published at its point; a
        // wider one spills onto the path, as the vendor's packing does.
        let expected = match command.value {
            0xfe42 => Published {
                path: U32::constant::<3>(),
                value: 0x42,
                ..Published::at(command.point.selector, command.point.path, 0)
            },
            value => Published::at(command.point.selector, command.point.path, value),
        };
        assert_eq!(pbus.published(), [expected], "{idle:?}");
        match forced {
            Ok(()) => {
                // Done: the last observation was idle and the transaction
                // is closed.
                assert_eq!(pbus.busy_at_last_read(), Some(false), "{idle:?}");
                assert!(!pbus.open(), "{idle:?}");
            }
            Err(exhausted) => {
                // The wait passed after the command: the last observation
                // was busy and the command is withdrawn.
                assert_eq!(exhausted, Unsettled);
                assert_eq!(pbus.busy_at_last_read(), Some(true), "{idle:?}");
                assert!(!pbus.open(), "{idle:?}");
                assert!(
                    matches!(idle, HostIdle::Never | HostIdle::NeverAfterCommand)
                        || matches!(idle, HostIdle::AfterEachCommand(busy) if busy > LAST_READ),
                    "{idle:?}"
                );
            }
        }
    }
}

#[test]
fn a_force_test_publishes_its_command_observes_until_idle_and_closes_it() {
    // SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_test` at 0x2f824228): one
    // read-modify-write of the command word that sets the transaction bit
    // with the selector, the value's low nine bits and the path with the
    // value's bits above them; the busy poll; the clear of the transaction
    // bit. Selector 3 on path 2 with 0xfe42: value 0x042, path 2 | 0x7f.
    let command = ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0xfe42);
    let publish = |hardware: &mut Hardware<'_, '_>| {
        pbus(hardware).modify_pbus_command(|w| {
            w.set_transaction_start()
                .set_selector(U32::from(Selector::DcoB))
                .set_test_value_of_command(0x042)
                .set_path_of_command(0b11);
        });
    };
    // Busy for 4 µs after its command: the wait's start sample, then one
    // sample before each observation, the third at 4 µs idle; the command
    // closed.
    same_accesses(
        PbusScript::Idle(HostIdle::AfterEachCommand(Duration::from_micros(4))),
        WifiBaseband::Enabled,
        |hardware, counter| {
            assert_eq!(force_test(hardware, command, settle(counter)), Ok(()));
        },
        |hardware, counter| {
            publish(hardware);
            let _ = counter.begin(Ask::Poll(settle(counter).limit()));
            counter.sample();
            for _ in 0..3 {
                counter.sample();
                let _ = pbus(hardware).read_status_clock_force();
            }
            pbus(hardware).modify_pbus_command(|w| {
                w.clear_transaction_start();
            });
        },
    );
    // Never idle: one observation a microsecond of the wait, the command
    // withdrawn after the last.
    same_accesses(
        PbusScript::Idle(HostIdle::Never),
        WifiBaseband::Enabled,
        |hardware, counter| {
            assert!(force_test(hardware, command, settle(counter)).is_err());
        },
        |hardware, counter| {
            publish(hardware);
            let _ = counter.begin(Ask::Poll(settle(counter).limit()));
            for _ in 0..OBSERVATIONS {
                let _ = pbus(hardware).read_status_clock_force();
            }
            pbus(hardware).modify_pbus_command(|w| {
                w.clear_transaction_start();
            });
        },
    );
}

#[test]
fn a_force_test_s_first_observation_is_its_wait_s_first_attempt() {
    let command = ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0);
    let observations = |idle| {
        let mut log = JournalLog::new(devices(PbusScript::Idle(idle), WifiBaseband::Enabled));
        let forced = on_journal(&mut log, |hardware, counter| {
            force_test(hardware, command, settle(counter))
        });
        let reads = log
            .accesses()
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION
                    && access.offset == offset!(status_clock_force::OFFSET)
            })
            .count();
        (forced.is_ok(), reads)
    };
    // A device never idle is observed once a microsecond of the wait, to
    // its last read.
    assert_eq!(observations(HostIdle::Never), (false, OBSERVATIONS));
    // Busy until the last read: done at it.
    assert_eq!(
        observations(HostIdle::AfterEachCommand(LAST_READ)),
        (true, OBSERVATIONS)
    );
    assert_eq!(
        observations(HostIdle::AfterEachCommand(
            LAST_READ
                .checked_add(Duration::from_micros(1))
                .expect("a test's time fits")
        )),
        (false, OBSERVATIONS)
    );
}

/// The model counts a command's busy from its own write: under
/// `AfterEachCommand` a second force test in the same run is as long busy
/// as the first, so it makes as many reads.
#[test]
fn a_second_force_test_in_a_run_is_as_long_busy_as_the_first() {
    let command = ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0);
    let status_reads = |log: &JournalLog<Devices>| {
        log.accesses()
            .iter()
            .filter(|access| {
                access.region == regions::fe::REGION
                    && access.offset == offset!(status_clock_force::OFFSET)
            })
            .count()
    };
    let mut log = JournalLog::new(devices(
        PbusScript::Idle(HostIdle::AfterEachCommand(Duration::from_micros(4))),
        WifiBaseband::Enabled,
    ));
    let first = on_journal(&mut log, |hardware, counter| {
        force_test(hardware, command, settle(counter))
    });
    let after_first = status_reads(&log);
    let second = on_journal(&mut log, |hardware, counter| {
        force_test(hardware, command, settle(counter))
    });
    assert_eq!((first, second), (Ok(()), Ok(())));
    // Busy for 4 µs after each command: three observations each.
    assert_eq!((after_first, status_reads(&log)), (3, 6));
}

/// The model publishes a force test on the transaction bit's rise alone: a
/// mode's write between two force tests leaves two published; a mode's
/// write that carries the bit of an open command publishes none.
#[test]
fn a_force_test_is_published_on_the_transaction_bit_s_rise_alone() {
    let first = ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 1);
    let second = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 2);
    let mut log = JournalLog::new(devices(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
    ));
    on_journal(&mut log, |hardware, counter| {
        assert_eq!(force_test(hardware, first, settle(counter)), Ok(()));
        pbus(hardware).set_debug_mode(DebugModeEnable::Enabled);
        assert_eq!(force_test(hardware, second, settle(counter)), Ok(()));
    });
    assert_eq!(
        log.answers().fe.pbus.published(),
        [
            Published::at(first.point.selector, first.point.path, 1),
            Published::at(second.point.selector, second.point.path, 2)
        ]
    );
    let mut log = JournalLog::new(devices(PbusScript::StuckFrom(0), WifiBaseband::Enabled));
    on_journal(&mut log, |hardware, _| {
        pbus(hardware).publish_command(first);
        pbus(hardware).set_debug_mode(DebugModeEnable::Disabled);
    });
    let pbus = &log.answers().fe.pbus;
    assert_eq!(
        pbus.published(),
        [Published::at(first.point.selector, first.point.path, 1)]
    );
    assert!(pbus.open());
}

/// A script busy after one command alone, longer than a wait: the command
/// before it ends done; it runs out and is withdrawn, so PBUS takes the next
/// as a command of its own and holds its value.
#[test]
fn a_command_that_runs_out_is_withdrawn_and_pbus_takes_the_next() {
    let tests: [ForceTest; 4] = core::array::from_fn(|value| {
        ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::First),
            u16::try_from(value).unwrap(),
        )
    });
    let busy = Duration::from_micros(LAST_READ.as_micros() + 5);
    let mut log = JournalLog::new(devices(
        PbusScript::BusyAfter { command: 1, busy },
        WifiBaseband::Enabled,
    ));
    on_journal(&mut log, |hardware, counter| {
        let ended = tests.map(|test| force_test(hardware, test, settle(counter)).is_ok());
        assert_eq!(ended, [true, false, true, true]);
    });
    let pbus = &log.answers().fe.pbus;
    assert_eq!(
        pbus.published(),
        [
            Published::at(tests[0].point.selector, tests[0].point.path, 0),
            Published::at(tests[1].point.selector, tests[1].point.path, 1),
            Published::at(tests[2].point.selector, tests[2].point.path, 2),
            Published::at(tests[3].point.selector, tests[3].point.path, 3)
        ]
    );
}

#[test]
fn a_jump_at_any_sample_leaves_a_force_test_done_with_the_same_accesses() {
    // At every sample in turn the counter jumps 100 µs, past the wait's
    // 20 µs, and the device answers at the next sample: the wait begins
    // after the publication, so it ends done.
    let command = ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0);
    let forced = |counter: &Jumping| {
        let mut log = JournalLog::new(devices(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
        ));
        let forced = on_journal(&mut log, |hardware, _| {
            force_test(hardware, command, counter.settle())
        });
        (forced, log.accesses())
    };
    let reference = Jumping::default();
    let (done, accesses) = forced(&reference);
    assert_eq!(done, Ok(()));
    for at in 1..=reference.samples() {
        assert_eq!(forced(&Jumping::at(at)), (done, accesses.clone()), "{at}");
    }
}

/// Each procedure of the modes writes both words, the one it leaves first; the way out of the
/// debug mode then reads the Wi-Fi baseband's enable.
///
/// SOURCE(esp32s31): ROM_REV0_PHY_PBUS (`phy_pbus_force_mode`: the work mode in `MODE`, the debug
/// mode in the command word, the load of `MODEM_SYSCON.WIFI_BB_CFG`).
#[test]
fn a_mode_is_entered_behind_the_one_it_leaves() {
    let quiet = PbusScript::Idle(HostIdle::AtFirstRead);
    same_accesses(
        quiet,
        WifiBaseband::Enabled,
        |hardware, _| super::debug_mode(hardware),
        |hardware, _| {
            let pbus = pbus(hardware);
            pbus.modify_mode(|w| {
                w.set_work_mode_enable(WorkModeEnable::Disabled);
            });
            pbus.modify_pbus_command(|w| {
                w.set_debug_mode_enable(DebugModeEnable::Enabled);
            });
        },
    );
    for (baseband, enable) in [
        (WifiBaseband::Enabled, PhyWifiEnable::Enabled),
        (WifiBaseband::Disabled, PhyWifiEnable::Disabled),
    ] {
        same_accesses(
            quiet,
            baseband,
            |hardware, _| assert_eq!(super::leave_debug_mode(hardware), enable),
            |hardware, _| {
                let bus = pbus(hardware);
                bus.modify_pbus_command(|w| {
                    w.set_debug_mode_enable(DebugModeEnable::Disabled);
                });
                bus.modify_mode(|w| {
                    w.set_work_mode_enable(WorkModeEnable::Enabled);
                });
                let _enable = oer_soc_espressif_esp32s31_hal::radio::phy::wifi_baseband(hardware);
            },
        );
    }
}

#[test]
fn the_boundaries_restore_stores_six_whole_words_in_order_without_a_read() {
    // SOURCE: ROM_REV0_PHY_SET_PBUS_REG.
    let mut log = JournalLog::new(devices(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
    ));
    on_journal(&mut log, |hardware, _| {
        super::memory::restore_group_boundaries(hardware)
    });
    let stores: std::vec::Vec<_> = log
        .accesses()
        .iter()
        .map(|access| (access.offset.get(), access.direction, access.value))
        .collect();
    let write = oer_portable_machine_model::Direction::Write;
    assert_eq!(
        stores,
        [
            (0x854, write, 0x0c08_0700),
            (0x858, write, 0x1915_140d),
            (0x85c, write, 0x1d1d_1c1a),
            (0x860, write, 0x2a26_251e),
            (0x864, write, 0x3733_322b),
            (0x868, write, 0x3b3b_3a38),
        ]
    );
}
