//! The DC/IQ estimator's operations on the journal of register accesses,
//! over its model: each operation against the PAC's accessors with literal
//! values on a second journal, what it returned, and the model's rules.

use oer_ip_espressif_fe_block::registers::estimator_control::{MeasurementEnable, StartEnable};
use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_portable_values_bounded::bits::{U16, U32};

use super::{
    DcIqAccumulatorSnapshot, EstimatorReadiness, Indications, SignalPowerSnapshot,
    capture_configuration, configure, read_dc_iq_accumulators, read_rxiq_mismatch,
    read_signal_power, read_total_power, restore_configuration, sample_activity,
    sample_indications, sample_readiness, set_measurement_enabled, set_start_enabled,
};
use crate::phy_blocks;
use crate::phy_blocks_mut;
use crate::radio::domain::PhyHardware;
use crate::radio::phy::pbus::ForceTest;
use crate::radio::phy::pbus::PbusPath;
use crate::radio::phy::pbus::PbusPoint;
use crate::radio::phy::pbus::Selector;
use crate::radio::phy::registers::journal::JournalPlacement;
use crate::radio::phy::registers::journal::RadioMemories;
use crate::radio::phy::registers::journal::with_hardware;
use oer_soc_espressif_esp32s31_testing_models::counter::Jumping;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Accumulators;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Activity;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Estimator;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::EstimatorScript;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Readiness;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Signal;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::Pbus;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a> =
    PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>, crate::radio::domain::WithCalibration>;

/// The accumulators and the signal words of the tests.
const DC: [i32; 3] = [0x1234, -0x0567, 0x0089_abcd];
const WORDS: [i32; 4] = [0x0004_5678, -0x0001_2345, 0x0002_3456, 0x0003_4567];

/// The models, the estimator as `script` says.
fn devices(script: EstimatorScript) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.fe.estimator = Estimator::new(script);
    devices
}

fn script(ready: Readiness, activity: Activity) -> EstimatorScript {
    EstimatorScript {
        ready,
        activity,
        accumulators: Accumulators::Constant(DC),
        signal: Signal::Constant(WORDS),
    }
}

fn on_journal<R>(log: &mut JournalLog<Devices>, run: impl FnOnce(&mut Hardware<'_, '_>) -> R) -> R {
    let memories = RadioMemories::new(log, 0);
    with_hardware(&*log, memories, run).expect("each memory holds its block's window")
}

/// `operation` and `expected`, each on a journal of its own over the
/// models of `script`, make the same accesses in the same order.
fn same_accesses(
    script: EstimatorScript,
    operation: impl FnOnce(&mut Hardware<'_, '_>),
    expected: impl FnOnce(&mut Hardware<'_, '_>),
) {
    let difference = compare_runs(
        || devices(script),
        |log| on_journal(log, operation),
        |log| on_journal(log, expected),
    );
    assert_eq!(difference, None);
}

#[test]
fn the_configuration_writes_its_two_codes_then_the_control() {
    // SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_enable` at
    // 0x2f82_89d4): the configuration's code 1, the control's code 2, then
    // the low fifteen control bits, each a read-modify-write.

    same_accesses(
        EstimatorScript::QUIET,
        |hardware| configure(hardware, U16::constant::<0x4123>()),
        |hardware| {
            let estimator = &mut phy_blocks_mut(hardware).phy_iq_estimator_oracle;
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
        (StartEnable::Enabled, MeasurementEnable::Enabled),
        (StartEnable::Disabled, MeasurementEnable::Disabled),
    ] {
        same_accesses(
            EstimatorScript::QUIET,
            |hardware| {
                set_start_enabled(hardware, start);
                set_measurement_enabled(hardware, measurement);
            },
            |hardware| {
                let estimator = &mut phy_blocks_mut(hardware).phy_iq_estimator_oracle;
                estimator.modify_estimator_control(|w| {
                    w.set_start_enable(start);
                });
                estimator.modify_estimator_control(|w| {
                    w.set_measurement_enable(measurement);
                });
            },
        );
        let mut log = JournalLog::new(devices(EstimatorScript::QUIET));
        on_journal(&mut log, |hardware| {
            set_start_enabled(hardware, start);
            set_measurement_enabled(hardware, measurement);
        });
        assert_eq!(
            log.answers().fe.estimator.enables(),
            (
                start == StartEnable::Enabled,
                measurement == MeasurementEnable::Enabled
            )
        );
    }
}

#[test]
fn a_restore_writes_the_saved_codes_window_and_enables() {
    // The capture reads both words; the restore writes the configuration's
    // code, the control's code and window, then each enable.
    same_accesses(
        EstimatorScript::QUIET,
        |hardware| {
            configure(hardware, U16::constant::<0x0123>());
            let saved = capture_configuration(hardware);
            configure(hardware, U16::constant::<0x0456>());
            set_start_enabled(hardware, StartEnable::Enabled);
            restore_configuration(hardware, saved);
        },
        |hardware| {
            configure(hardware, U16::constant::<0x0123>());
            let estimator = &mut phy_blocks_mut(hardware).phy_iq_estimator_oracle;
            let _config = estimator.read_estimator_config();
            let _control = estimator.read_estimator_control();
            configure(hardware, U16::constant::<0x0456>());
            set_start_enabled(hardware, StartEnable::Enabled);
            let estimator = &mut phy_blocks_mut(hardware).phy_iq_estimator_oracle;
            estimator.modify_estimator_config(|w| {
                w.set_bits_26_27_opaque(U32::constant::<1>());
            });
            estimator.modify_estimator_control(|w| {
                w.set_bits_19_20_opaque(U32::constant::<2>())
                    .set_bits_2_16_opaque(U32::constant::<0x0123>());
            });
            estimator.modify_estimator_control(|w| {
                w.set_start_enable(StartEnable::Disabled);
            });
            estimator.modify_estimator_control(|w| {
                w.set_measurement_enable(MeasurementEnable::Disabled);
            });
        },
    );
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
                configure(hardware, U16::ZERO);
                assert_eq!(sample_readiness(hardware), expected);
            },
            |hardware| {
                configure(hardware, U16::ZERO);
                let estimator = &phy_blocks(hardware).phy_iq_estimator_oracle;
                let _ready = estimator.read_estimator_ready_status();
                if expected != EstimatorReadiness::Ready {
                    let _active = estimator.read_word_08d0_opaque();
                }
            },
        );
    }
}

#[test]
fn the_indications_read_ready_then_the_pair_whichever_ready_reads() {
    for (ready, activity, expected) in [
        (
            Readiness::After(0),
            Activity::First(1),
            Indications {
                ready: true,
                opaque_pair: 0b11,
            },
        ),
        (
            Readiness::Never,
            Activity::First(0),
            Indications {
                ready: false,
                opaque_pair: 0,
            },
        ),
    ] {
        same_accesses(
            script(ready, activity),
            |hardware| {
                configure(hardware, U16::ZERO);
                assert_eq!(sample_indications(hardware), expected);
            },
            |hardware| {
                configure(hardware, U16::ZERO);
                let estimator = &phy_blocks(hardware).phy_iq_estimator_oracle;
                let _ready = estimator.read_estimator_ready_status();
                let _active = estimator.read_word_08d0_opaque();
            },
        );
    }
}

#[test]
fn the_activity_is_one_read_of_the_pair() {
    for (activity, active) in [(Activity::First(1), true), (Activity::First(0), false)] {
        same_accesses(
            script(Readiness::Never, activity),
            |hardware| assert_eq!(sample_activity(hardware), active),
            |hardware| {
                let _active = phy_blocks(hardware)
                    .phy_iq_estimator_oracle
                    .read_word_08d0_opaque();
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
                read_dc_iq_accumulators(hardware),
                DcIqAccumulatorSnapshot {
                    i: 0x1234,
                    q: -0x0567,
                    power: 0x0089_abcd,
                }
            );
        },
        |hardware| {
            let estimator = &phy_blocks(hardware).phy_iq_estimator_oracle;
            let _i = estimator.read_dc_i_accumulator();
            let _q = estimator.read_dc_q_accumulator();
            let _power = estimator.read_power_accumulator();
        },
    );
    same_accesses(
        script,
        |hardware| assert_eq!(read_total_power(hardware), 0x0089_abcd),
        |hardware| {
            let _power = phy_blocks(hardware)
                .phy_iq_estimator_oracle
                .read_power_accumulator();
        },
    );
}

#[test]
fn each_signal_reading_has_its_vendor_s_order() {
    let script = script(Readiness::After(0), Activity::First(0));
    let words = SignalPowerSnapshot {
        sum_i: 0x0004_5678,
        difference_i: -0x0001_2345,
        difference_q: 0x0002_3456,
        sum_q: 0x0003_4567,
    };
    // SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR: `phy_rxiq_get_mis` reads the sum
    // of I, the sum of Q, the difference of Q, the difference of I.
    same_accesses(
        script,
        |hardware| assert_eq!(read_rxiq_mismatch(hardware), words),
        |hardware| {
            let estimator = &phy_blocks(hardware).phy_iq_estimator_oracle;
            let _ = estimator.read_signal_power_sum_i();
            let _ = estimator.read_signal_power_sum_q();
            let _ = estimator.read_signal_power_difference_q();
            let _ = estimator.read_signal_power_difference_i();
        },
    );
    // `phy_get_rx_sig_pwr`: the sum of I, the sum of Q, the difference of
    // I, the difference of Q.
    same_accesses(
        script,
        |hardware| assert_eq!(read_signal_power(hardware), words),
        |hardware| {
            let estimator = &phy_blocks(hardware).phy_iq_estimator_oracle;
            let _ = estimator.read_signal_power_sum_i();
            let _ = estimator.read_signal_power_sum_q();
            let _ = estimator.read_signal_power_difference_i();
            let _ = estimator.read_signal_power_difference_q();
        },
    );
}

/// The readiness of `reads` samples after a write of the control, then of
/// `more` after a second write, with the model's reads of the ready status
/// and of the activity.
fn readiness(script: EstimatorScript, reads: u32, more: u32) -> (std::vec::Vec<bool>, (u32, u32)) {
    let mut log = JournalLog::new(devices(script));
    let seen = on_journal(&mut log, |hardware| {
        let mut seen = std::vec::Vec::new();
        for reads in [reads, more] {
            set_start_enabled(hardware, StartEnable::Enabled);
            for _ in 0..reads {
                seen.push(sample_readiness(hardware) == EstimatorReadiness::Ready);
            }
        }
        seen
    });
    let estimator = &log.answers().fe.estimator;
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
    let mut log = JournalLog::new(devices(quiet(Readiness::After(0))));
    let seen = on_journal(&mut log, |hardware| sample_readiness(hardware));
    assert_eq!(seen, EstimatorReadiness::Quiet);
}

#[test]
fn the_activity_follows_its_script() {
    let mut log = JournalLog::new(devices(script(Readiness::Never, Activity::FromEstimate(2))));
    let seen = on_journal(&mut log, |hardware| {
        (0..3)
            .map(|_| {
                let active = sample_activity(hardware);
                let _ = read_dc_iq_accumulators(hardware);
                active
            })
            .collect::<std::vec::Vec<_>>()
    });
    assert_eq!(seen, [false, false, true]);
    assert_eq!(log.answers().fe.estimator.estimates(), 3);
    let mut log = JournalLog::new(devices(script(Readiness::Never, Activity::First(2))));
    let seen = on_journal(&mut log, |hardware| {
        (0..3)
            .map(|_| sample_activity(hardware))
            .collect::<std::vec::Vec<_>>()
    });
    assert_eq!(seen, [true, true, false]);
}

/// The accumulators of three estimates, PBUS forcing each of `forces`
/// before its estimate.
fn estimates(accumulators: Accumulators, forces: [&[ForceTest]; 3]) -> std::vec::Vec<[i32; 3]> {
    let mut log = JournalLog::new(devices(EstimatorScript {
        accumulators,
        ..EstimatorScript::QUIET
    }));
    on_journal(&mut log, |hardware| {
        forces
            .iter()
            .map(|forces| {
                for force in *forces {
                    let counter = Jumping::at(0);
                    crate::radio::phy::pbus::force_test(hardware, *force, counter.settle())
                        .expect("PBUS is idle");
                }
                let read = read_dc_iq_accumulators(hardware);
                [read.i, read.q, read.power]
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
}

#[test]
fn the_signal_words_follow_their_script() {
    let measured = |signal| {
        let mut log = JournalLog::new(devices(EstimatorScript {
            signal,
            ..EstimatorScript::QUIET
        }));
        let sums = on_journal(&mut log, |hardware| {
            (0..6)
                .map(|_| read_signal_power(hardware).sum_i)
                .collect::<std::vec::Vec<_>>()
        });
        assert_eq!(log.answers().fe.estimator.measurements(), 6);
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
    let mut log = JournalLog::new(devices(EstimatorScript::QUIET));
    let other = PbusPoint::new(Selector::Bb, PbusPath::First);
    let results = on_journal(&mut log, |hardware| {
        for value in [3, 0x1a5] {
            let counter = Jumping::at(0);
            crate::radio::phy::pbus::force_test(
                hardware,
                ForceTest::new(LEVEL, value),
                counter.settle(),
            )
            .expect("PBUS is idle");
        }
        crate::radio::phy::pbus::read_result(hardware, LEVEL)
    });
    let pbus: &Pbus = &log.answers().fe.pbus;
    assert_eq!(
        (
            pbus.forced(LEVEL.selector, LEVEL.path),
            pbus.forced(other.selector, other.path)
        ),
        (Some(0x1a5), None)
    );
    // Unscripted, the results read as written.
    assert_eq!(results, 0);
    let mut scripted = devices(EstimatorScript::QUIET);
    scripted.fe.pbus = Pbus::with_bb_results(
        PbusScript::Idle(HostIdle::AtFirstRead),
        Some([0x105, 0x07f]),
    );
    let mut log = JournalLog::new(scripted);
    let results = on_journal(&mut log, |hardware| {
        [other, LEVEL].map(|point| crate::radio::phy::pbus::read_result(hardware, point))
    });
    assert_eq!(results, [0x105, 0x07f]);
}
