//! The power detector's and the TX DC measurement's operations on the
//! journal of register accesses, over their models: each operation against
//! the PAC's accessors with literal values on a second journal, what it
//! returned, and the models' rules.

use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_portable_values_bounded::bits::U32;
use std::vec::Vec;

use super::{
    configure_txdc_sar, prepare_txdc_calibration, restore_txdc_calibration, sample_ready,
    sample_sar, trigger_sar, write_reference,
};
use crate::phy_blocks_mut;
use crate::radio::domain::PhyHardware;
use crate::radio::phy::registers::journal::JournalPlacement;
use crate::radio::phy::registers::journal::RadioMemories;
use crate::radio::phy::registers::journal::with_hardware;
use crate::system::owner::SharedPhyAccess;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::Comparator;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::Measurement;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::TxDcMeasurement;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::TxDcScript;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::Conversion;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::Samples;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::Sar;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::SarScript;

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a> =
    PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>, crate::radio::domain::WithCalibration>;

/// The models, the SAR and the TX DC measurement as `sar` and `tx_dc` say.
fn devices(sar: SarScript, tx_dc: TxDcScript) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.fe.sar = Sar::new(sar);
    devices.fe.tx_dc = TxDcMeasurement::new(tx_dc);
    devices
}

fn quiet() -> Devices {
    devices(SarScript::QUIET, TxDcScript::QUIET)
}

/// `run` over the chip's blocks, every word of memory `fill`.
fn on_journal<R>(
    log: &mut JournalLog<Devices>,
    fill: u32,
    run: impl FnOnce(&mut Hardware<'_, '_>) -> R,
) -> R {
    let memories = RadioMemories::new(log, fill);
    with_hardware(&*log, memories, run).expect("each memory holds its block's window")
}

/// `operation` and `expected`, each on a journal of its own over quiet
/// models and memory of `fill`, make the same accesses in the same order.
fn same_accesses(
    fill: u32,
    operation: impl FnOnce(&mut Hardware<'_, '_>),
    expected: impl FnOnce(&mut Hardware<'_, '_>),
) {
    let difference = compare_runs(
        quiet,
        |log| on_journal(log, fill, operation),
        |log| on_journal(log, fill, expected),
    );
    assert_eq!(difference, None);
}

#[test]
fn a_sar_trigger_clears_then_sets_its_bit() {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_tone_start`): the
    // trigger cleared then set, each a read-modify-write.
    same_accesses(
        0,
        |hardware| trigger_sar(hardware),
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
            fe.modify_power_detector_control(|w| {
                w.clear_sar_trigger();
            });
            fe.modify_power_detector_control(|w| {
                w.set_sar_trigger();
            });
        },
    );
}

/// A sample reads the four result words in order, as rev0 ROM
/// `phy_read_sar_dout` (FE +0x81c to +0x828); readiness is one read of its
/// own.
#[test]
fn a_sample_reads_the_four_result_words_and_readiness_one_of_its_own() {
    same_accesses(
        0,
        |hardware| {
            let _ready = sample_ready(hardware);
            let _sample = sample_sar(hardware);
        },
        |hardware| {
            let fe = &phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
            let _ready = fe.read_power_detector_sar_control_status();
            let _sample = fe.read_power_detector_sar_result();
            let _ = fe.read_power_detector_sar_result_1();
            let _ = fe.read_power_detector_sar_result_2();
            let _ = fe.read_power_detector_sar_result_3();
        },
    );
}

#[test]
fn a_reference_is_one_whole_write() {
    same_accesses(
        u32::MAX,
        |hardware| write_reference(hardware, 0x016a),
        |hardware| {
            phy_blocks_mut(hardware)
                .phy_baseband_config_oracle
                .fe
                .write_power_detector_reference(|w| {
                    w.set_reference_code(0x016a);
                });
        },
    );
}

#[test]
fn the_tx_dc_sar_mode_is_one_read_modify_write_of_its_field() {
    same_accesses(
        u32::MAX,
        |hardware| configure_txdc_sar(hardware),
        |hardware| {
            phy_blocks_mut(hardware)
                .phy_baseband_config_oracle
                .fe
                .modify_power_detector_sar_control_status(|w| {
                    w.set_bits_12_13_opaque(U32::constant::<1>());
                });
        },
    );
}

#[test]
fn the_tx_dc_fields_are_set_then_written_back_to_the_registration_s_values_unread() {
    // SOURCE: phy_txdc_cal_pwdet_init (pinned esp-phy-lib): 0xf0 and 0x78,
    // at the end the two fields back and the SAR mode 3. The vendor reads
    // the two first to write them back; ours writes the registration's
    // 0x64 and 0x50 and reads nothing. The memory reads all
    // ones: a captured value would be 0xff, unlike the known values.
    same_accesses(
        u32::MAX,
        |hardware| {
            prepare_txdc_calibration(hardware);
            restore_txdc_calibration(hardware);
        },
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
            fe.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0xf0);
            });
            fe.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0x78);
            });
            fe.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0x64);
            });
            fe.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0x50);
            });
            fe.modify_power_detector_sar_control_status(|w| {
                w.set_bits_12_13_opaque(U32::constant::<3>());
            });
        },
    );
}

#[test]
fn a_tx_dc_measurement_sets_enable_then_pulses_start_and_its_clear_drops_both() {
    // SOURCE: ROM_REV0_PHY_TXDC_CAL: the enable set, the start cleared then
    // set; the ready flag one read, the I then the Q comparator a read
    // each; the enable then the start cleared.
    same_accesses(
        0,
        |hardware| {
            hardware.trigger_tx_dc_measurement();
            let _ready = hardware.tx_dc_measurement_is_ready();
            let _comparators = hardware.sample_tx_dc_comparators();
            hardware.clear_tx_dc_measurement();
        },
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.set_measurement_enable();
            });
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.clear_measurement_start();
            });
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.set_measurement_start();
            });
            let _ready = fe.read_tx_dc_measurement_control_status();
            let _i = fe.read_tx_dc_measurement_control_status();
            let _q = fe.read_tx_dc_measurement_control_status();
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.clear_measurement_enable();
            });
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.clear_measurement_start();
            });
        },
    );
}

/// The SAR's readiness at each of `reads` reads after each of `triggers`
/// triggers, and the conversions it counted.
fn sar_readiness(script: SarScript, triggers: usize, reads: usize) -> (Vec<bool>, u32) {
    let mut log = JournalLog::new(devices(script, TxDcScript::QUIET));
    let seen = on_journal(&mut log, 0, |hardware| {
        let mut seen = Vec::new();
        seen.push(sample_ready(hardware));
        for _ in 0..triggers {
            trigger_sar(hardware);
            seen.extend((0..reads).map(|_| sample_ready(hardware)));
        }
        seen
    });
    (seen, log.answers().fe.sar.conversions())
}

#[test]
fn a_conversion_reads_ready_as_its_script_says_from_each_trigger() {
    let script = |ready| SarScript {
        ready,
        samples: Samples::Constant(0),
    };
    // None started: not ready; then after two reads since each trigger.
    let (seen, conversions) = sar_readiness(script(Conversion::After(2)), 2, 3);
    assert_eq!(seen, [false, false, false, true, false, false, true]);
    assert_eq!(conversions, 2);
    let (seen, _) = sar_readiness(script(Conversion::After(0)), 1, 2);
    assert_eq!(seen, [false, true, true]);
    let (seen, conversions) = sar_readiness(script(Conversion::Never), 2, 2);
    assert_eq!(seen, [false; 5]);
    assert_eq!(conversions, 2);
}

#[test]
fn a_write_that_keeps_the_trigger_set_starts_no_conversion() {
    let mut log = JournalLog::new(devices(
        SarScript {
            ready: Conversion::After(1),
            samples: Samples::Constant(0),
        },
        TxDcScript::QUIET,
    ));
    let seen = on_journal(&mut log, 0, |hardware| {
        trigger_sar(hardware);
        let first = sample_ready(hardware);
        // The calibration field rewritten, the trigger still set.
        phy_blocks_mut(hardware)
            .phy_baseband_config_oracle
            .fe
            .modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0x78);
            });
        [first, sample_ready(hardware)]
    });
    assert_eq!(seen, [false, true]);
    assert_eq!(log.answers().fe.sar.conversions(), 1);
}

#[test]
fn the_samples_follow_their_script() {
    let samples = |samples| {
        let mut log = JournalLog::new(devices(
            SarScript {
                ready: Conversion::After(0),
                samples,
            },
            TxDcScript::QUIET,
        ));
        let read = on_journal(&mut log, 0, |hardware| {
            [0; 4].map(|_: u8| sample_sar(hardware))
        });
        assert_eq!(log.answers().fe.sar.samples(), 4);
        read
    };
    assert_eq!(samples(Samples::Constant(0x1abc)), [0x1abc; 4]);
    assert_eq!(
        samples(Samples::Cycling {
            base: 0x0f0,
            step: 37,
            period: 50,
        }),
        [0x0f0, 0x0f0 + 37, 0x0f0 + 24, 0x0f0 + 11]
    );
    assert_eq!(
        samples(Samples::Listed(&[0x101, 0x102])),
        [0x101, 0x102, 0x102, 0x102]
    );
    assert_eq!(samples(Samples::Listed(&[])), [0; 4]);
}

/// A sample of the forced codes reads the power of the codes PBUS last
/// forced at the second paths of DCO A and DCO B, 0 for one never forced.
#[test]
fn a_sample_of_the_forced_codes_reads_their_power() {
    use crate::radio::phy::pbus::{ForceTest, PbusPath, PbusPoint, Selector, force_test};
    const LIMIT: oer_portable_time_contracts_settle::SettleLimit =
        match oer_portable_time_contracts_settle::SettleLimit::new(
            oer_portable_time_values::Duration::from_micros(20),
        ) {
            Some(limit) => limit,
            None => panic!("the test wait is within the settle bound"),
        };
    let mut log = JournalLog::new(devices(
        SarScript {
            ready: Conversion::After(0),
            samples: Samples::OfDcos(|[a, b]| a.wrapping_mul(2).wrapping_add(b)),
        },
        TxDcScript::QUIET,
    ));
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let read = with_hardware(log, memories, |hardware| {
        let force = |hardware: &mut Hardware<'_, '_>, selector, path, value| {
            let wait = oer_portable_time_contracts_settle::Settle::new(LIMIT, log);
            force_test(
                hardware,
                ForceTest::new(PbusPoint::new(selector, path), value),
                wait,
            )
            .expect("PBUS is idle");
        };
        let mut read = Vec::new();
        force(hardware, Selector::DcoA, PbusPath::Second, 0x10);
        read.push(sample_sar(hardware));
        force(hardware, Selector::DcoB, PbusPath::Second, 3);
        // A code at another path changes nothing.
        force(hardware, Selector::DcoA, PbusPath::First, 0x40);
        read.push(sample_sar(hardware));
        force(hardware, Selector::DcoA, PbusPath::Second, 0x11);
        read.push(sample_sar(hardware));
        read
    })
    .expect("each memory holds its block's window");
    assert_eq!(read, [0x20, 0x23, 0x25]);
}

/// A cycling comparator is high while the reads before it, modulo its
/// period, lie in its window.
#[test]
fn a_cycling_comparator_is_high_within_its_window() {
    let mut log = JournalLog::new(devices(
        SarScript::QUIET,
        TxDcScript {
            ready: Measurement::After(0),
            i: Comparator::Cycling {
                every: 4,
                from: 1,
                until: 3,
            },
            q: Comparator::Constant(false),
        },
    ));
    let seen = on_journal(&mut log, 0, |hardware| {
        [0; 6].map(|_: u8| hardware.sample_tx_dc_comparators()[0])
    });
    // The comparators' two reads a sample: the I comparator's is the first
    // of each pair, after 0, 2, 4, 6, 8 and 10 reads.
    assert_eq!(seen, [false, true, false, true, false, true]);
}

#[test]
fn a_measurement_reads_ready_and_its_comparators_as_its_script_says() {
    let mut log = JournalLog::new(devices(
        SarScript::QUIET,
        TxDcScript {
            ready: Measurement::After(1),
            i: Comparator::Constant(true),
            q: Comparator::Cycling {
                every: 3,
                from: 0,
                until: 1,
            },
        },
    ));
    let seen = on_journal(&mut log, 0, |hardware| {
        let before = hardware.tx_dc_measurement_is_ready();
        hardware.trigger_tx_dc_measurement();
        let ready = [
            hardware.tx_dc_measurement_is_ready(),
            hardware.tx_dc_measurement_is_ready(),
        ];
        // Reads 3 and 4 of the word, then 5 and 6.
        let comparators = [
            hardware.sample_tx_dc_comparators(),
            hardware.sample_tx_dc_comparators(),
        ];
        (before, ready, comparators)
    });
    assert_eq!(seen, (false, [false, true], [[true, false], [true, true]]));
    assert_eq!(log.answers().fe.tx_dc.measurements(), 1);
    let mut never = JournalLog::new(devices(
        SarScript::QUIET,
        TxDcScript {
            ready: Measurement::Never,
            ..TxDcScript::QUIET
        },
    ));
    let ready = on_journal(&mut never, 0, |hardware| {
        hardware.trigger_tx_dc_measurement();
        [0; 3].map(|_: u8| hardware.tx_dc_measurement_is_ready())
    });
    assert_eq!(ready, [false; 3]);
}

#[test]
fn the_power_control_tone_clears_its_stop_and_scales_then_arms_its_first_path_at_the_step() {
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE: the stop field cleared, the
    // two DAC scale bytes 0, the TX gain compensation 0, the two paths'
    // selectors' low bits, then the first path armed at the step negated
    // with the selector's upper byte, the second path cleared. Selector
    // 0x103 at step 40: low bits 3, upper byte 0x40, negated step 0xd8.
    use oer_ip_espressif_fe_block::registers::tone_path_1_control as path_1;
    same_accesses(
        u32::MAX,
        |hardware| hardware.configure_power_control_tone(0x103, 40),
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
            fe.modify_front_end_and_tone_stop_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<0>());
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_16_23_opaque(0);
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_8_15_opaque(0);
            });
            fe.store_tx_gain_compensation(
                oer_ip_espressif_fe_block::registers::tx_gain_compensation::Whole {
                    bits_0_7_opaque: 0,
                    bits_8_15_opaque: 0,
                    bits_16_23_opaque: 0,
                    bits_24_31_opaque: 0,
                },
            );
            fe.write_tx_gain_compensation_aux(|w| {
                w.set_value(0);
            });
            fe.modify_tone_selector_control(|w| {
                w.set_path_0_selector_low(U32::constant::<3>());
            });
            fe.modify_tone_selector_control(|w| {
                w.set_path_1_selector_low(U32::constant::<0>());
            });
            fe.modify_tone_path_0_control(|w| {
                w.set_selector_high(0x40)
                    .set_bits_8_9_opaque(U32::constant::<0>())
                    .set_negated_step_or_attenuation(0xd8)
                    .set_tone_enable_or_arm(crate::types::PhyTone::Armed)
                    .set_bits_19_21_opaque(U32::constant::<0>())
                    .set_bits_22_23_opaque(U32::constant::<0>())
                    .set_txiq_polarity_image(U32::constant::<0>());
            });
            fe.modify_tone_path_1_control(|w| {
                w.set_selector_high(path_1::SelectorHigh::Cleared)
                    .set_bits_8_9_opaque(path_1::Bits8_9Opaque::Cleared)
                    .set_negated_step_or_attenuation(path_1::NegatedStepOrAttenuation::Cleared)
                    .clear_tone_enable_or_arm()
                    .set_bits_19_27_opaque(path_1::Bits19_27Opaque::Cleared);
            });
        },
    );
}

#[test]
fn the_power_detector_s_tone_stop_disarms_both_paths_and_restores_the_scales() {
    // SOURCE: ROM_REV0_PHY_START_STOP_TX_TONE (`phy_stop_tx_tone(1)`): both
    // paths off, the stop field 3, then the two DAC scale bytes 0xff.
    same_accesses(
        0,
        |hardware| hardware.stop_power_detector_tone(),
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
            fe.modify_tone_path_0_control(|w| {
                w.set_tone_enable_or_arm(crate::types::PhyTone::Disarmed);
            });
            fe.modify_tone_path_1_control(|w| {
                w.clear_tone_enable_or_arm();
            });
            fe.modify_front_end_and_tone_stop_control(|w| {
                w.set_bits_0_1_opaque(U32::constant::<3>());
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_16_23_opaque(0xff);
            });
            fe.modify_dac_scale_control(|w| {
                w.set_bits_8_15_opaque(0xff);
            });
        },
    );
}

#[test]
fn the_tone_s_arm_is_one_read_modify_write_of_its_bit() {
    for tone in [
        crate::types::PhyTone::Armed,
        crate::types::PhyTone::Disarmed,
    ] {
        same_accesses(
            0,
            |hardware| hardware.set_power_detector_tone(tone),
            |hardware| {
                phy_blocks_mut(hardware)
                    .phy_baseband_config_oracle
                    .fe
                    .modify_tone_path_0_control(|w| {
                        w.set_tone_enable_or_arm(tone);
                    });
            },
        );
    }
}

#[test]
fn the_power_detector_s_enable_clears_three_bits_sets_its_sar_and_reference_and_circuit_four() {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_en_pwdet` and its
    // `phy_pwdet_sar2_init`): bits 2, 1 and 3 of the control cleared, the
    // SAR's mode 3 and its bit 9 cleared, the reference 0x16a, then the
    // circuit's mode 4; `phy_txcal_debuge_mode_`: the circuit's mode 2.
    same_accesses(
        u32::MAX,
        |hardware| {
            super::configure_enabled(hardware);
            super::configure_calibration_mode(hardware);
        },
        |hardware| {
            let blocks = phy_blocks_mut(hardware);
            let fe = &mut blocks.phy_baseband_config_oracle.fe;
            fe.modify_power_detector_control(|w| {
                w.clear_bit_2_opaque();
            });
            fe.modify_power_detector_control(|w| {
                w.clear_bit_1_opaque();
            });
            fe.modify_power_detector_control(|w| {
                w.clear_bit_3_opaque();
            });
            fe.modify_power_detector_sar_control_status(|w| {
                w.set_bits_12_13_opaque(U32::constant::<3>());
            });
            fe.modify_power_detector_sar_control_status(|w| {
                w.clear_bit_9_opaque();
            });
            fe.write_power_detector_reference(|w| {
                w.set_reference_code(0x016a);
            });
            blocks.lp_aon_clkrst.modify_rtc_sar2_pwdet_cct(|w| {
                w.set_rtc_sar2_pwdet_cct(U32::constant::<4>());
            });
            blocks.lp_aon_clkrst.modify_rtc_sar2_pwdet_cct(|w| {
                w.set_rtc_sar2_pwdet_cct(U32::constant::<2>());
            });
        },
    );
}

#[test]
fn the_background_mode_enables_the_detector_selects_mode_four_then_sets_bit_16() {
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_en_pwdet`,
    // `phy_pwdet_sar2_init`): three control bits cleared, the SAR's two
    // bits set and bit 9 cleared, the reference 0x016a, the circuit mode
    // four, then the background bit.
    use crate::radio::phy::on_journal::{quiet, same_accesses};
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| {
                super::configure_background(hardware);
            },
            |hardware| {
                let blocks = phy_blocks_mut(hardware);
                let bb = &mut blocks.phy_baseband_config_oracle;
                bb.fe.modify_power_detector_control(|w| {
                    w.clear_bit_2_opaque();
                });
                bb.fe.modify_power_detector_control(|w| {
                    w.clear_bit_1_opaque();
                });
                bb.fe.modify_power_detector_control(|w| {
                    w.clear_bit_3_opaque();
                });
                bb.fe.modify_power_detector_sar_control_status(|w| {
                    w.set_bits_12_13_opaque(U32::constant::<0x3>());
                });
                bb.fe.modify_power_detector_sar_control_status(|w| {
                    w.clear_bit_9_opaque();
                });
                bb.fe.write_power_detector_reference(|w| {
                    w.set_reference_code(0x016a);
                });
                blocks.lp_aon_clkrst.modify_rtc_sar2_pwdet_cct(|w| {
                    w.set_rtc_sar2_pwdet_cct(U32::constant::<4>());
                });
                blocks
                    .phy_baseband_config_oracle
                    .fe
                    .modify_power_detector_control(|w| {
                        w.set_bit_16_opaque();
                    });
            },
        );
    }
}

#[test]
fn the_initialization_writes_its_registers_then_circuit_four() {
    use crate::radio::phy::on_journal::{quiet, same_accesses};
    // SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init`): the
    // baseband's six stores hold their own test (`baseband::ops::tests`).
    for fill in [0, u32::MAX] {
        same_accesses(
            quiet,
            fill,
            |hardware| {
                super::initialize_registers(hardware);
            },
            |hardware| {
                let blocks = phy_blocks_mut(hardware);
                crate::radio::phy::baseband::ops::initialize_power_detector_registers(
                    &mut blocks.phy_baseband_config_oracle,
                );
                blocks.lp_aon_clkrst.modify_rtc_sar2_pwdet_cct(|w| {
                    w.set_rtc_sar2_pwdet_cct(U32::constant::<4>());
                });
            },
        );
    }
}
