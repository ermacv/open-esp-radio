//! The power detector's operations on the journal of register accesses, over its model: each against
//! the generated accessors with literal values on a second journal, what it returned, and the model's
//! rules.

use oer_ip_espressif_fe_block::power_detector::{DetectorReference, TxDcPowerDetector};
use oer_ip_espressif_fe_block::{
    power_detector::{POWER_DETECTOR_REGISTRATION_CALIBRATION, POWER_DETECTOR_REGISTRATION_TABLE},
    registers::{self as fe, Baseband},
};
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_ip_espressif_fe_model::{
    power_detector::{Samples, SarScript},
    transmit_dc_offset::TxDcScript,
};
use oer_portable_machine_model::{JournalLog, RunDuration};
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U32;

use super::on_journal::{Devices, Placed, devices, on_journal, quiet, same};

/// `operation` and `expected` on the front end's settings make the same accesses over memory of no
/// bits and of every bit set.
fn same_on_baseband(
    operation: impl for<'l> Fn(&mut Baseband<Placed<'l, Devices>>),
    expected: impl for<'l> Fn(&mut Baseband<Placed<'l, Devices>>),
) {
    for fill in [0, u32::MAX] {
        same(
            quiet,
            fill,
            |hardware| operation(&mut hardware.baseband),
            |hardware| expected(&mut hardware.baseband),
        );
    }
}

#[test]
fn a_sar_trigger_clears_then_sets_its_bit() {
    // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_tone_start`): the
    // trigger cleared then set, each a read-modify-write.
    same(
        quiet,
        0,
        |hardware| hardware.baseband.trigger_power_detector_sar(),
        |hardware| {
            let fe = &mut hardware.baseband;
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
    same(
        quiet,
        0,
        |hardware| {
            let _ready = hardware.baseband.power_detector_ready();
            let _sample = hardware.baseband.power_detector_sar_sample();
        },
        |hardware| {
            let fe = &hardware.baseband;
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
    same(
        quiet,
        u32::MAX,
        |hardware| {
            hardware
                .baseband
                .set_power_detector_reference(DetectorReference::new(0x016a))
        },
        |hardware| {
            hardware.baseband.write_power_detector_reference(|w| {
                w.set_reference_code(0x016a);
            });
        },
    );
}

#[test]
fn the_tx_dc_sar_mode_is_one_read_modify_write_of_its_field() {
    same(
        quiet,
        u32::MAX,
        |hardware| hardware.baseband.configure_txdc_power_detector_sar(),
        |hardware| {
            hardware
                .baseband
                .modify_power_detector_sar_control_status(|w| {
                    w.set_bits_12_13_opaque(U32::constant::<1>());
                });
        },
    );
}

#[test]
fn the_tx_dc_fields_are_set_then_written_back_to_the_registration_s_values_unread() {
    // SOURCE(esp32s31): phy_txdc_cal_pwdet_init (pinned esp-phy-lib): 0xf0 and 0x78,
    // at the end the two fields back and the SAR mode 3. The vendor reads
    // the two first to write them back; ours writes the registration's
    // 0x64 and 0x50 and reads nothing. The memory reads all
    // ones: a captured value would be 0xff, unlike the known values.
    same(
        quiet,
        u32::MAX,
        |hardware| {
            hardware.baseband.apply_txdc_power_detector_calibration();
            hardware.baseband.restore_txdc_power_detector();
        },
        |hardware| {
            let fe = &mut hardware.baseband;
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
fn the_power_detector_initialization_writes_its_tables_and_reference_0xaaaa() {
    // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_reg_init`).
    same_on_baseband(
        |bb| {
            bb.initialize_power_detector_registers();
        },
        |bb| {
            bb.write_word_0810_opaque(|w| {
                w.set_bits_0_31_opaque(0x0f0f_0fff);
            });
            bb.store_power_detector_table_1(fe::power_detector_table_1::Whole {
                bits_0_7_opaque: 0x64,
                bits_8_31_opaque: U32::constant::<0xff0f>(),
            });
            bb.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0x50);
            });
            bb.write_power_detector_reference(|w| {
                w.set_reference_code(0xaaaa);
            });
            bb.modify_power_detector_control(|w| {
                w.set_bits_20_22_opaque(U32::constant::<0x2>());
            });
        },
    );
}

#[test]
fn the_power_detector_s_fields_are_written_back_to_the_registration_s_values() {
    // Whatever the fields hold, the write-back writes the registration's
    // 0x64 and 0x50, then the SAR control's two bits; it reads nothing to
    // write back.
    use oer_portable_machine_model::JournalLog;

    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(quiet());
        on_journal(&mut log, fill, |hardware| {
            let bb = &mut hardware.baseband;
            bb.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0x11);
            });
            bb.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0x22);
            });
            bb.restore_txdc_power_detector();
            assert_eq!(bb.read_power_detector_table_1().bits_0_7_opaque(), 0x64);
            assert_eq!(bb.read_power_detector_control().bits_4_11_opaque(), 0x50);
            assert_eq!(
                bb.read_power_detector_sar_control_status()
                    .bits_12_13_opaque()
                    .get(),
                0x3
            );
        });
    }
}

#[test]
fn the_registration_s_power_detector_values_are_what_its_initialization_writes() {
    // The constants the write-back writes are the initialization's: its
    // table image's low byte and its calibration field.
    use oer_portable_machine_model::JournalLog;

    for fill in [0, u32::MAX] {
        let mut log = JournalLog::new(quiet());
        on_journal(&mut log, fill, |hardware| {
            let bb = &mut hardware.baseband;
            bb.initialize_power_detector_registers();
            assert_eq!(
                bb.read_power_detector_table_1().bits_0_7_opaque(),
                POWER_DETECTOR_REGISTRATION_TABLE
            );
            assert_eq!(
                bb.read_power_detector_control().bits_4_11_opaque(),
                POWER_DETECTOR_REGISTRATION_CALIBRATION
            );
        });
    }
}

/// The SAR's readiness at each of `reads` reads, a microsecond apart, after each of `triggers`
/// triggers, and the conversions it counted.
fn sar_readiness(script: SarScript, triggers: usize, reads: usize) -> (Vec<bool>, u32) {
    let mut log = JournalLog::new(devices(script, TxDcScript::QUIET));
    let seen = on_journal(&mut log, 0, |hardware| {
        let mut seen = Vec::new();
        seen.push(hardware.baseband.power_detector_ready());
        for _ in 0..triggers {
            hardware.baseband.trigger_power_detector_sar();
            seen.extend((0..reads).map(|_| {
                let ready = hardware.baseband.power_detector_ready();
                hardware.time.advance(RunDuration::from_micros(1));
                ready
            }));
        }
        seen
    });
    (seen, log.answers().sar.conversions())
}

#[test]
fn a_conversion_reads_ready_as_its_script_says_from_each_trigger() {
    let script = |ready| SarScript {
        ready,
        samples: Samples::Constant(0),
    };
    // None started: not ready; then from two microseconds behind each trigger.
    let (seen, conversions) =
        sar_readiness(script(Readiness::After(Duration::from_micros(2))), 2, 3);
    assert_eq!(seen, [false, false, false, true, false, false, true]);
    assert_eq!(conversions, 2);
    let (seen, _) = sar_readiness(script(Readiness::AtFirstRead), 1, 2);
    assert_eq!(seen, [false, true, true]);
    let (seen, conversions) = sar_readiness(script(Readiness::Never), 2, 2);
    assert_eq!(seen, [false; 5]);
    assert_eq!(conversions, 2);
}

#[test]
fn a_write_that_keeps_the_trigger_set_starts_no_conversion() {
    let mut log = JournalLog::new(devices(
        SarScript {
            ready: Readiness::After(Duration::from_micros(1)),
            samples: Samples::Constant(0),
        },
        TxDcScript::QUIET,
    ));
    let seen = on_journal(&mut log, 0, |hardware| {
        hardware.baseband.trigger_power_detector_sar();
        let first = hardware.baseband.power_detector_ready();
        hardware.time.advance(RunDuration::from_micros(1));
        // The calibration field rewritten, the trigger still set.
        hardware.baseband.modify_power_detector_control(|w| {
            w.set_bits_4_11_opaque(0x78);
        });
        [first, hardware.baseband.power_detector_ready()]
    });
    assert_eq!(seen, [false, true]);
    assert_eq!(log.answers().sar.conversions(), 1);
}

#[test]
fn the_samples_follow_their_script() {
    let samples = |samples| {
        let mut log = JournalLog::new(devices(
            SarScript {
                ready: Readiness::AtFirstRead,
                samples,
            },
            TxDcScript::QUIET,
        ));
        let read = on_journal(&mut log, 0, |hardware| {
            [0; 4].map(|_: u8| hardware.baseband.power_detector_sar_sample().get())
        });
        assert_eq!(log.answers().sar.samples(), 4);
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
    use oer_ip_espressif_fe_block::{
        pbus::{ForceTest, PbusPoint},
        registers::pbus_command::{Path as PbusPath, Selector},
    };
    let mut log = JournalLog::new(devices(
        SarScript {
            ready: Readiness::AtFirstRead,
            samples: Samples::OfDcos(|[a, b]| a.wrapping_mul(2).wrapping_add(b)),
        },
        TxDcScript::QUIET,
    ));
    let read = on_journal(&mut log, 0, |hardware| {
        let mut force = |selector, path, value| {
            let bus = &mut hardware.pbus;
            bus.publish_command(ForceTest::new(PbusPoint::new(selector, path), value));
            assert!(!bus.is_busy(), "PBUS is idle");
            bus.clear_transaction();
            hardware.baseband.power_detector_sar_sample().get()
        };
        let first = force(Selector::DcoA, PbusPath::Second, 0x10);
        force(Selector::DcoB, PbusPath::Second, 3);
        // A code at another path changes nothing.
        let second = force(Selector::DcoA, PbusPath::First, 0x40);
        [first, second, force(Selector::DcoA, PbusPath::Second, 0x11)]
    });
    assert_eq!(read, [0x20, 0x23, 0x25]);
}

#[test]
fn the_enable_clears_three_bits_sets_its_sar_and_reference_and_the_background_bit_is_apart() {
    // SOURCE(esp32s31): ROM_REV0_PHY_POWER_DETECTOR (`phy_en_pwdet` and its
    // `phy_pwdet_sar2_init`): bits 2, 1 and 3 of the control cleared, the
    // SAR's mode 3 and its bit 9 cleared, the reference 0x16a.
    same_on_baseband(
        |bb| {
            bb.configure_power_detector_enabled();
            bb.enable_power_detector_background_control();
        },
        |fe| {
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
            fe.modify_power_detector_control(|w| {
                w.set_bit_16_opaque();
            });
        },
    );
}

#[test]
fn an_observation_reads_both_fields_and_writes_nothing() {
    let mut log = JournalLog::new(quiet());
    on_journal(&mut log, 0xa5a5_1234, |hardware| {
        assert_eq!(
            hardware.baseband.observe_txdc_power_detector(),
            TxDcPowerDetector {
                table: 0x34,
                calibration: 0x23,
            }
        );
    });
    assert!(
        log.accesses()
            .iter()
            .all(|access| access.direction == oer_portable_machine_model::Direction::Read)
    );
}
