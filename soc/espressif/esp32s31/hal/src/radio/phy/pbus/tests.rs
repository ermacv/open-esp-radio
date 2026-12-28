//! PBUS's operations on the journal of register accesses, each against
//! the PAC's accessors with literal values on a second journal, over the
//! PBUS and modem models; the force test's endings and observations.

use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_portable_time_contracts_settle::{Ask, Settle, SettleCounter, SettleLimit, Unsettled};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;
use oer_soc_espressif_esp32s31_pac::fe::{
    mode::WorkModeEnable,
    pbus_command::DebugModeEnable,
    status_clock_force::{Bit14Opaque, Bit15Opaque, TxClockEnablePair},
};

use super::{Fault, ForceTest, PbusPath, PbusPoint, PhyClockPair, Selector, force_test};
use crate::phy_blocks;
use crate::phy_blocks_mut;
use crate::radio::domain::PhyHardware;
use crate::radio::phy::registers::journal::JournalPlacement;
use crate::radio::phy::registers::journal::RadioMemories;
use crate::radio::phy::registers::journal::with_hardware;
use crate::types::PhyForceTxRxPhase;
use oer_soc_espressif_esp32s31_testing_models::counter::Jumping;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::Published;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::regions;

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
type Hardware<'h, 'a> =
    PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>, crate::radio::domain::WithCalibration>;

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
            Err(fault) => {
                // The wait passed after the command: the last observation
                // was busy and the command is withdrawn.
                assert_eq!(
                    fault,
                    Fault {
                        command,
                        exhausted: Unsettled
                    }
                );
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
        phy_blocks_mut(hardware).phy_pbus.modify_pbus_command(|w| {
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
                let _ = phy_blocks(hardware).phy_pbus.read_status_clock_force();
            }
            phy_blocks_mut(hardware).phy_pbus.modify_pbus_command(|w| {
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
                let _ = phy_blocks(hardware).phy_pbus.read_status_clock_force();
            }
            phy_blocks_mut(hardware).phy_pbus.modify_pbus_command(|w| {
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
                    && access.offset
                        == oer_portable_machine_model::offset!(
                            oer_soc_espressif_esp32s31_pac::fe::status_clock_force::OFFSET
                        )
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
                    && access.offset
                        == oer_portable_machine_model::offset!(
                            oer_soc_espressif_esp32s31_pac::fe::status_clock_force::OFFSET
                        )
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
    use oer_soc_espressif_family_radio_phy::pbus::PbusAccess;
    let first = ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 1);
    let second = ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 2);
    let mut log = JournalLog::new(devices(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
    ));
    on_journal(&mut log, |hardware, counter| {
        assert_eq!(force_test(hardware, first, settle(counter)), Ok(()));
        super::port(hardware).enable_debug_mode();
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
        super::ops::publish_command(&mut phy_blocks_mut(hardware).phy_pbus, first);
        super::port(hardware).disable_debug_mode();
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
fn a_force_txrx_phase_replaces_its_four_bits() {
    // SOURCE: ROM_REV0_PHY_CLOCK_FORCE (`phy_force_txrx_off` at
    // 0x2f827bb0: a fresh read and replacement of bits 11:8 a phase).
    for phase in [
        PhyForceTxRxPhase::EnableInitialPhase,
        PhyForceTxRxPhase::EnableFinalPhase,
        PhyForceTxRxPhase::DisableInitialPhase,
        PhyForceTxRxPhase::DisableFinalPhase,
    ] {
        same_accesses(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            |hardware, _| super::configure_force_txrx(hardware, phase),
            |hardware, _| {
                phy_blocks_mut(hardware)
                    .phy_pbus
                    .modify_status_clock_force(|w| {
                        w.set_bits_8_11_opaque(phase);
                    });
            },
        );
    }
}

/// An answer that gives every nine-bit field of every word a value of its
/// own: word `n`'s fields at bits 0, 9 and 18 read `3n + 1`, `3n + 2` and
/// `3n + 3`.
fn every_field_its_own(read: &oer_portable_machine_model::Read) -> u32 {
    let word = read.offset.get() / 4;
    let field = |place: u32| word.wrapping_mul(3).wrapping_add(place) & 0x1ff;
    field(1) | field(2) << 9 | field(3) << 18
}

type Answer = fn(&oer_portable_machine_model::Read) -> u32;
type Answered<'h, 'a> =
    PhyHardware<'h, JournalPlacement<'a, Answer, Unmarked>, crate::radio::domain::WithCalibration>;

#[test]
fn each_point_reads_its_own_field() {
    // SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_rd` and its jump tables at
    // 0x2f84d910 and 0x2f84d924): one read of the point's result word, the
    // point's nine-bit field of it.
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    type Field = fn(&Answered<'_, '_>) -> oer_portable_values_bounded::bits::U32<9>;
    let fields: [(Selector, PbusPath, Field); 12] = [
        (Rfrx, First, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_3()
                .bits_18_26_opaque()
        }),
        (Rfrx, Second, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_3()
                .bits_9_17_opaque()
        }),
        (Bb, First, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_0()
                .bits_9_17_opaque()
        }),
        (Bb, Second, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_0()
                .result_window_0_rx_dco()
        }),
        (DcoA, First, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_1()
                .bits_0_8_opaque()
        }),
        (DcoA, Second, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_2()
                .bits_18_26_opaque()
        }),
        (DcoB, First, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_2()
                .bits_9_17_opaque()
        }),
        (DcoB, Second, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_2()
                .bits_0_8_opaque()
        }),
        (RftxA, First, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_3()
                .bits_0_8_opaque()
        }),
        (RftxA, Second, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_4()
                .bits_18_26_opaque()
        }),
        (RftxB, First, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_4()
                .bits_9_17_opaque()
        }),
        (RftxB, Second, |h| {
            phy_blocks(h)
                .phy_pbus
                .read_read_result_4()
                .bits_9_17_opaque()
        }),
    ];
    let on = |log: &mut JournalLog<Answer>, run: &dyn Fn(&Answered<'_, '_>) -> u32| {
        let memories = RadioMemories::new(log, 0);
        with_hardware(log, memories, |hardware| run(hardware))
            .expect("each memory holds its block's window")
    };
    for (selector, path, field) in fields {
        let (mut read, mut expected) = (0, 0);
        let difference = compare_runs(
            || every_field_its_own as Answer,
            |log| {
                read = on(log, &|hardware| {
                    u32::from(super::read_result(hardware, PbusPoint::new(selector, path)))
                });
            },
            |log| expected = on(log, &|hardware| field(hardware).get()),
        );
        assert_eq!(difference, None, "{selector:?} {path:?}");
        assert_eq!(read, expected, "{selector:?} {path:?}");
    }
}

#[test]
fn each_point_reads_its_own_result_and_the_fifth_selector_one_for_both_paths() {
    use oer_portable_machine_model::Read;
    // Every word answers an image of its own: a field read from it names
    // the word and its place in it.
    let answers = |read: &Read| read.offset.get().wrapping_mul(0x9e37_79b1).rotate_left(7);
    let selectors = [
        Selector::Rfrx,
        Selector::Bb,
        Selector::DcoA,
        Selector::DcoB,
        Selector::RftxA,
        Selector::RftxB,
    ];
    let mut results = std::vec::Vec::new();
    for selector in selectors {
        for path in [PbusPath::First, PbusPath::Second] {
            let mut log = JournalLog::new(answers);
            let memories = RadioMemories::new(&mut log, 0);
            let result = with_hardware(&log, memories, |hardware| {
                super::read_result(hardware, PbusPoint::new(selector, path))
            })
            .expect("each memory holds its block's window");
            // One read of one word, a nine-bit result.
            let accesses = log.accesses();
            assert_eq!(accesses.len(), 1, "{selector:?} {path:?}");
            assert!(result < 1 << 9, "{selector:?} {path:?}");
            results.push(((selector, path), result));
        }
    }
    // The fifth selector answers both paths from one window.
    let fifth: std::vec::Vec<u16> = results
        .iter()
        .filter(|((selector, _), _)| *selector == Selector::RftxB)
        .map(|(_, result)| *result)
        .collect();
    assert_eq!(fifth.len(), 2);
    assert_eq!(fifth[0], fifth[1]);
    // The other points, and the fifth once, read eleven different results.
    let mut distinct: std::vec::Vec<u16> = results
        .iter()
        .filter(|((selector, path), _)| *selector != Selector::RftxB || *path == PbusPath::First)
        .map(|(_, result)| *result)
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), 11, "{results:?}");
}

#[test]
fn the_rx_clock_pair_sets_both_its_bits_together() {
    // SOURCE: ROM_REV0_PHY_CLOCK_FORCE (`phy_set_rxclk_en` at 0x2f827cf6:
    // one read-modify-write of bits 14 and 15).
    for (pair, first, second) in [
        (
            PhyClockPair::Enabled,
            Bit14Opaque::Enabled,
            Bit15Opaque::Enabled,
        ),
        (
            PhyClockPair::Disabled,
            Bit14Opaque::Disabled,
            Bit15Opaque::Disabled,
        ),
    ] {
        same_accesses(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            |hardware, _| super::configure_rx_clock(hardware, pair),
            |hardware, _| {
                phy_blocks_mut(hardware)
                    .phy_pbus
                    .modify_status_clock_force(|w| {
                        w.set_bit_14_opaque(first).set_bit_15_opaque(second);
                    });
            },
        );
    }
}

#[test]
fn the_tx_clock_pair_sets_its_field() {
    // SOURCE: ROM_REV0_PHY_CLOCK_FORCE (`phy_set_txclk_en` at 0x2f827cd2:
    // one read-modify-write of the pair).
    for (pair, field) in [
        (PhyClockPair::Enabled, TxClockEnablePair::Enabled),
        (PhyClockPair::Disabled, TxClockEnablePair::Disabled),
    ] {
        same_accesses(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            |hardware, _| super::configure_tx_clock(hardware, pair),
            |hardware, _| {
                phy_blocks_mut(hardware)
                    .phy_pbus
                    .modify_status_clock_force(|w| {
                        w.set_tx_clock_enable_pair(field);
                    });
            },
        );
    }
}

#[test]
fn the_port_sets_the_work_and_debug_modes_and_reads_the_baseband_s_enable() {
    use oer_soc_espressif_family_radio_phy::pbus::{PbusAccess, PbusContext};
    // SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_force_mode`: the work mode in
    // `MODE`, the debug mode in the command word, the load of
    // `MODEM_SYSCON.WIFI_BB_CFG`).
    for (enabled, work, debug) in [
        (true, WorkModeEnable::Enabled, DebugModeEnable::Enabled),
        (false, WorkModeEnable::Disabled, DebugModeEnable::Disabled),
    ] {
        same_accesses(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            |hardware, _| {
                let mut port = super::port(hardware);
                if enabled {
                    port.enable_work_mode();
                    port.enable_debug_mode();
                } else {
                    port.disable_work_mode();
                    port.disable_debug_mode();
                }
            },
            |hardware, _| {
                let pbus = &mut phy_blocks_mut(hardware).phy_pbus;
                pbus.modify_mode(|w| {
                    w.set_work_mode_enable(work);
                });
                pbus.modify_pbus_command(|w| {
                    w.set_debug_mode_enable(debug);
                });
            },
        );
    }
    for (baseband, enabled) in [
        (WifiBaseband::Enabled, true),
        (WifiBaseband::Disabled, false),
    ] {
        let (mut read, mut expected) = (None, None);
        same_accesses(
            PbusScript::Idle(HostIdle::AtFirstRead),
            baseband,
            |hardware, _| read = Some(super::port(hardware).wifi_baseband_enabled()),
            |hardware, _| {
                expected = Some(
                    phy_blocks(hardware)
                        .modem_syscon_radio
                        .read_wifi_bb_cfg()
                        .wifi_enable()
                        == oer_soc_espressif_esp32s31_pac::modem_syscon::wifi_bb_cfg::WifiEnable::Enabled,
                );
            },
        );
        assert_eq!(read, expected, "{baseband:?}");
        assert_eq!(read, Some(enabled), "{baseband:?}");
    }
}

#[test]
fn the_rxiq_root_status_sets_its_two_bits_one_after_the_other_and_clears_the_second() {
    // SOURCE: BLOB_LIBPHY_PHY_RXIQ_CAL_INIT: two read-modify-writes, bit 14
    // then bit 15; the suffix clears bit 15.
    same_accesses(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        |hardware, _| {
            let pbus = &mut phy_blocks_mut(hardware).phy_pbus;
            super::ops::configure_rxiq_root_status(pbus);
            super::ops::clear_rxiq_root_status_second(pbus);
        },
        |hardware, _| {
            let pbus = &mut phy_blocks_mut(hardware).phy_pbus;
            pbus.modify_status_clock_force(|w| {
                w.set_bit_14_opaque(Bit14Opaque::Enabled);
            });
            pbus.modify_status_clock_force(|w| {
                w.set_bit_15_opaque(Bit15Opaque::Enabled);
            });
            pbus.modify_status_clock_force(|w| {
                w.set_bit_15_opaque(Bit15Opaque::Disabled);
            });
        },
    );
}

#[test]
fn the_front_end_s_pbus_edge_sets_bit_20_of_the_first_result_word() {
    // SOURCE: ROM_REV0_PHY_FE_REG_INIT: its first edge.
    same_accesses(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        |hardware, _| super::ops::initialize_front_end(&mut phy_blocks_mut(hardware).phy_pbus),
        |hardware, _| {
            phy_blocks_mut(hardware).phy_pbus.modify_read_result_0(|w| {
                w.set_bit_20_opaque();
            });
        },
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
