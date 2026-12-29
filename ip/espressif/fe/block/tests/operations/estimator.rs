//! The estimator's operations on the journal of register accesses, over its model: each operation
//! against the accessors with literal values on a second journal, what it returned, and the
//! model's rules.

use oer_ip_espressif_fe_block::{
    estimator::{Accumulated, Correlations, DcIqAccumulatorSnapshot, EstimatorReadiness},
    pbus::{ForceTest, PbusPoint},
    registers::{
        estimator_control::{EstimatorEnable, MeasurementStart},
        pbus_command::{Path as PbusPath, Selector},
    },
};
use oer_ip_espressif_fe_model::{
    estimator::{Accumulators, Activity, EstimatorScript, Readiness, Signal},
    pbus::{Pbus, PbusScript},
};
use oer_portable_machine_model::{JournalLog, host_idle::HostIdle};
use oer_portable_values_bounded::bits::{U16, U32};

use crate::on_journal::{Devices, FrontEnd, on_journal, same};

/// The accumulators and the signal words of the tests.
const DC: [i32; 3] = [0x1234, -0x0567, 0x0089_abcd];
const WORDS: [i32; 4] = [0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567];

fn script(ready: Readiness, activity: Activity) -> EstimatorScript {
    EstimatorScript {
        ready,
        beside: 0,
        activity,
        accumulators: Accumulators::Constant(DC),
        signal: Signal::Constant(WORDS),
    }
}

/// `operation` and `expected` make the same accesses over the models of `script`.
fn same_accesses(
    script: EstimatorScript,
    operation: impl FnOnce(&mut FrontEnd<'_, Devices>),
    expected: impl FnOnce(&mut FrontEnd<'_, Devices>),
) {
    same(|| Devices::new(script), 0, operation, expected);
}

/// A force test on an idle bus: its command, then its end.
fn force(hardware: &mut FrontEnd<'_, Devices>, command: ForceTest) {
    hardware.pbus.publish_command(command);
    assert!(!hardware.pbus.is_busy(), "PBUS is idle");
    hardware.pbus.clear_transaction();
}

#[test]
fn the_configuration_writes_its_two_codes_then_the_control() {
    // SOURCE(esp32s31): ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_enable` at
    // 0x2f82_89d4): the configuration's code 1, the control's code 2, then
    // the low fifteen control bits, each a read-modify-write.

    same_accesses(
        EstimatorScript::QUIET,
        |hardware| hardware.estimator.configure(U16::constant::<0x4123>()),
        |hardware| {
            let estimator = &mut hardware.estimator;
            estimator.modify_estimator_config(|w| {
                w.set_bits_26_27_opaque(U32::constant::<1>());
            });
            estimator.modify_estimator_control(|w| {
                w.set_bits_19_20_opaque(U32::constant::<2>());
            });
            estimator.modify_estimator_control(|w| {
                w.set_bits_2_16_opaque(U32::constant::<0x4123>());
            });
        },
    );
}

#[test]
fn each_enable_is_one_read_modify_write_of_its_bit() {
    for (start, measurement) in [
        (EstimatorEnable::Enabled, MeasurementStart::Started),
        (EstimatorEnable::Disabled, MeasurementStart::Stopped),
    ] {
        same_accesses(
            EstimatorScript::QUIET,
            |hardware| {
                hardware.estimator.set_estimator_enabled(start);
                hardware.estimator.set_measurement_started(measurement);
            },
            |hardware| {
                let estimator = &mut hardware.estimator;
                estimator.modify_estimator_control(|w| {
                    w.set_estimator_enable(start);
                });
                estimator.modify_estimator_control(|w| {
                    w.set_measurement_start(measurement);
                });
            },
        );
        let mut log = JournalLog::new(Devices::new(EstimatorScript::QUIET));
        on_journal(&mut log, 0, |hardware| {
            hardware.estimator.set_estimator_enabled(start);
            hardware.estimator.set_measurement_started(measurement);
        });
        assert_eq!(
            log.answers().estimator.enables(),
            (
                start == EstimatorEnable::Enabled,
                measurement == MeasurementStart::Started
            )
        );
    }
}

#[test]
fn readiness_reads_the_activity_only_while_not_ready() {
    for (ready, activity, expected) in [
        (
            Readiness::After(0),
            Activity::First(1),
            EstimatorReadiness::Ready,
        ),
        (
            Readiness::Never,
            Activity::First(1),
            EstimatorReadiness::Active,
        ),
        (
            Readiness::Never,
            Activity::First(0),
            EstimatorReadiness::Quiet,
        ),
    ] {
        let script = script(ready, activity);
        same_accesses(
            script,
            |hardware| {
                hardware.estimator.configure(U16::ZERO);
                assert_eq!(hardware.estimator.sample_readiness(), expected);
            },
            |hardware| {
                hardware.estimator.configure(U16::ZERO);
                let estimator = &hardware.estimator;
                let _ready = estimator.read_estimator_ready_status();
                if expected != EstimatorReadiness::Ready {
                    let _active = estimator.read_word_08d0_opaque();
                }
            },
        );
    }
}

#[test]
fn the_activity_is_one_read_of_the_pair() {
    for (activity, active) in [(Activity::First(1), true), (Activity::First(0), false)] {
        same_accesses(
            script(Readiness::Never, activity),
            |hardware| assert_eq!(hardware.estimator.sample_activity(), active),
            |hardware| {
                let _active = hardware.estimator.read_word_08d0_opaque();
            },
        );
    }
}

#[test]
fn the_accumulators_read_i_q_then_power() {
    let script = script(Readiness::After(0), Activity::First(0));
    same_accesses(
        script,
        |hardware| {
            assert_eq!(
                hardware.estimator.read_dc_iq_accumulators(),
                DcIqAccumulatorSnapshot {
                    i: Accumulated::new(0x1234),
                    q: Accumulated::new(-0x0567),
                    power: Accumulated::new(0x0089_abcd),
                }
            );
        },
        |hardware| {
            let estimator = &hardware.estimator;
            let _i = estimator.read_dc_i_accumulator();
            let _q = estimator.read_dc_q_accumulator();
            let _power = estimator.read_power_accumulator();
        },
    );
    same_accesses(
        script,
        |hardware| {
            assert_eq!(
                hardware.estimator.read_total_power(),
                Accumulated::new(0x0089_abcd)
            )
        },
        |hardware| {
            let _power = hardware.estimator.read_power_accumulator();
        },
    );
}

#[test]
fn each_signal_reading_has_its_vendor_s_order() {
    let script = script(Readiness::After(0), Activity::First(0));
    let words = Correlations {
        first: Accumulated::new(0x0004_5678),
        second: Accumulated::new(-0x0001_2345),
        third: Accumulated::new(0x0002_3456),
        fourth: Accumulated::new(0x0003_4567),
    };
    // SOURCE(esp32s31): ROM_REV0_PHY_IQ_ESTIMATOR: `phy_rxiq_get_mis` reads the sum
    // of I, the sum of Q, the difference of Q, the difference of I.
    same_accesses(
        script,
        |hardware| assert_eq!(hardware.estimator.read_rxiq_mismatch(), words),
        |hardware| {
            let estimator = &hardware.estimator;
            let _ = estimator.read_correlation_0();
            let _ = estimator.read_correlation_3();
            let _ = estimator.read_correlation_2();
            let _ = estimator.read_correlation_1();
        },
    );
    // `phy_get_rx_sig_pwr`: the sum of I, the sum of Q, the difference of
    // I, the difference of Q.
    same_accesses(
        script,
        |hardware| assert_eq!(hardware.estimator.read_signal_power(), words),
        |hardware| {
            let estimator = &hardware.estimator;
            let _ = estimator.read_correlation_0();
            let _ = estimator.read_correlation_3();
            let _ = estimator.read_correlation_1();
            let _ = estimator.read_correlation_2();
        },
    );
}

/// The readiness of `reads` samples after a write of the control, then of
/// `more` after a second write, with the model's reads of the ready status
/// and of the activity.
fn readiness(script: EstimatorScript, reads: u32, more: u32) -> (Vec<bool>, (u32, u32)) {
    let mut log = JournalLog::new(Devices::new(script));
    let seen = on_journal(&mut log, 0, |hardware| {
        let mut seen = Vec::new();
        for reads in [reads, more] {
            hardware
                .estimator
                .set_estimator_enabled(EstimatorEnable::Enabled);
            for _ in 0..reads {
                seen.push(hardware.estimator.sample_readiness() == EstimatorReadiness::Ready);
            }
        }
        seen
    });
    let estimator = &log.answers().estimator;
    (seen, (estimator.ready_reads(), estimator.activity_reads()))
}

#[test]
fn the_ready_status_follows_its_script_from_each_control_write() {
    let quiet = |ready| script(ready, Activity::First(0));
    // After two reads since each write of the control.
    let (seen, _) = readiness(quiet(Readiness::After(2)), 3, 3);
    assert_eq!(seen, [false, false, true, false, false, true]);
    // For the run's first two reads.
    let (seen, _) = readiness(quiet(Readiness::For(2)), 3, 3);
    assert_eq!(seen, [true, true, false, false, false, false]);
    let (seen, reads) = readiness(quiet(Readiness::Never), 2, 1);
    assert_eq!(seen, [false; 3]);
    // Each not-ready sample read the activity too.
    assert_eq!(reads, (3, 3));
    // One whose control was never written is ready at no read.
    let mut log = JournalLog::new(Devices::new(quiet(Readiness::After(0))));
    let seen = on_journal(&mut log, 0, |hardware| {
        hardware.estimator.sample_readiness()
    });
    assert_eq!(seen, EstimatorReadiness::Quiet);
}

#[test]
fn the_activity_follows_its_script() {
    let mut log = JournalLog::new(Devices::new(script(
        Readiness::Never,
        Activity::FromEstimate(2),
    )));
    let seen = on_journal(&mut log, 0, |hardware| {
        (0..3)
            .map(|_| {
                let active = hardware.estimator.sample_activity();
                let _ = hardware.estimator.read_dc_iq_accumulators();
                active
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(seen, [false, false, true]);
    assert_eq!(log.answers().estimator.estimates(), 3);
    let mut log = JournalLog::new(Devices::new(script(Readiness::Never, Activity::First(2))));
    let seen = on_journal(&mut log, 0, |hardware| {
        (0..3)
            .map(|_| hardware.estimator.sample_activity())
            .collect::<Vec<_>>()
    });
    assert_eq!(seen, [true, true, false]);
}

/// The accumulators of three estimates, PBUS forcing each of `forces`
/// before its estimate.
fn estimates(accumulators: Accumulators, forces: [&[ForceTest]; 3]) -> Vec<[i32; 3]> {
    let mut log = JournalLog::new(Devices::new(EstimatorScript {
        accumulators,
        ..EstimatorScript::QUIET
    }));
    on_journal(&mut log, 0, |hardware| {
        forces
            .iter()
            .map(|forces| {
                for command in *forces {
                    force(hardware, *command);
                }
                let read = hardware.estimator.read_dc_iq_accumulators();
                [read.i, read.q, read.power].map(Accumulated::get)
            })
            .collect()
    })
}

const LEVEL: PbusPoint = PbusPoint::new(Selector::Bb, PbusPath::Second);

#[test]
fn the_accumulators_follow_their_script() {
    let none: &[ForceTest] = &[];
    assert_eq!(
        estimates(
            Accumulators::Changing {
                before: [1, 2, 3],
                from: 2,
                after: [4, 5, 6],
            },
            [none; 3]
        ),
        [[1, 2, 3], [1, 2, 3], [4, 5, 6]]
    );
    assert_eq!(
        estimates(
            Accumulators::ByLevel {
                level_0: [1, 2, 3],
                raised: [4, 5, 6],
            },
            [
                none,
                &[ForceTest::new(LEVEL, 7)],
                &[ForceTest::new(LEVEL, 0)]
            ]
        ),
        [[1, 2, 3], [4, 5, 6], [1, 2, 3]]
    );
    // The second paths' codes less 0x100 and 0x0f0, each code 3: I 2, Q
    // -1. With the level raised, the first paths' less 0x20 and 0x40 too,
    // a path not yet forced adding nothing: I 2 + 1, then Q -1 + 4.
    let dco = |selector, path, code| ForceTest::new(PbusPoint::new(selector, path), code);
    assert_eq!(
        estimates(
            Accumulators::ByCodes {
                first: [0x20, 0x40],
                second: [0x100, 0x0f0],
                scale: 3,
                power: 9,
            },
            [
                &[
                    dco(Selector::DcoA, PbusPath::Second, 0x102),
                    dco(Selector::DcoB, PbusPath::Second, 0x0ef),
                ],
                &[
                    dco(Selector::DcoA, PbusPath::First, 0x21),
                    ForceTest::new(LEVEL, 1),
                ],
                &[dco(Selector::DcoB, PbusPath::First, 0x44)],
            ]
        ),
        [[6, -3, 9], [9, -3, 9], [9, 9, 9]]
    );
    // By the codes of all four paths, whatever the level; one not yet forced is zero.
    assert_eq!(
        estimates(
            Accumulators::OfDcos(|codes| {
                let [first, second] = [codes.first, codes.second].map(|path| path.map(i32::from));
                [first[0] - second[0], first[1] - second[1], 7]
            }),
            [
                none,
                &[
                    dco(Selector::DcoA, PbusPath::First, 5),
                    dco(Selector::DcoB, PbusPath::Second, 3),
                ],
                &[
                    dco(Selector::DcoA, PbusPath::Second, 9),
                    dco(Selector::DcoB, PbusPath::First, 4),
                ],
            ]
        ),
        [[0, 0, 7], [5, -3, 7], [-4, 1, 7]]
    );
}

#[test]
fn the_signal_words_follow_their_script() {
    let measured = |signal| {
        let mut log = JournalLog::new(Devices::new(EstimatorScript {
            signal,
            ..EstimatorScript::QUIET
        }));
        let sums = on_journal(&mut log, 0, |hardware| {
            (0..6)
                .map(|_| hardware.estimator.read_signal_power().first.get())
                .collect::<Vec<_>>()
        });
        assert_eq!(log.answers().estimator.measurements(), 6);
        sums
    };
    assert_eq!(
        measured(Signal::InPairs([1, 0, 0, 0], [2, 0, 0, 0])),
        [1, 1, 2, 2, 1, 1]
    );
    assert_eq!(
        measured(Signal::Dip {
            words: [1, 0, 0, 0],
            low: [2, 0, 0, 0],
            from: 2,
            count: 3,
        }),
        [1, 1, 2, 2, 2, 1]
    );
}

#[test]
fn pbus_holds_each_point_s_last_value_and_its_scripted_results() {
    let mut log = JournalLog::new(Devices::new(EstimatorScript::QUIET));
    let other = PbusPoint::new(Selector::Bb, PbusPath::First);
    let results = on_journal(&mut log, 0, |hardware| {
        for value in [3, 0x1a5] {
            force(hardware, ForceTest::new(LEVEL, value));
        }
        hardware.pbus.read_result(LEVEL).get()
    });
    let pbus: &Pbus = &log.answers().pbus;
    assert_eq!(
        (
            pbus.forced(LEVEL.selector, LEVEL.path),
            pbus.forced(other.selector, other.path)
        ),
        (Some(0x1a5), None)
    );
    // Unscripted, the results read as written.
    assert_eq!(results, 0);
    let mut scripted = Devices::new(EstimatorScript::QUIET);
    scripted.pbus = Pbus::with_bb_results(
        PbusScript::Idle(HostIdle::AtFirstRead),
        Some([0x105, 0x07f]),
    );
    let mut log = JournalLog::new(scripted);
    let results = on_journal(&mut log, 0, |hardware| {
        [other, LEVEL].map(|point| hardware.pbus.read_result(point).get())
    });
    assert_eq!(results, [0x105, 0x07f]);
}

/// Busy for so many reads behind each command, whatever the time, and idle before the first.
#[test]
fn a_bus_busy_for_reads_counts_them_behind_each_command() {
    let mut devices = Devices::new(EstimatorScript::QUIET);
    devices.pbus = Pbus::new(PbusScript::BusyReads(2));
    let mut log = JournalLog::new(devices);
    let busy = on_journal(&mut log, 0, |hardware| {
        let bus = &mut hardware.pbus;
        let before = bus.is_busy();
        let behind = [1, 2].map(|value| {
            bus.publish_command(ForceTest::new(LEVEL, value));
            let busy = [(); 4].map(|()| bus.is_busy());
            bus.clear_transaction();
            busy
        });
        (before, behind)
    });
    assert_eq!(busy, (false, [[true, true, false, false]; 2]));
}
