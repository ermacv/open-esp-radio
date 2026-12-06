//! The power detector's and the TX DC measurement's operations on the
//! journal of register accesses, over their models: each operation against
//! the PAC's accessors with literal values on a second journal, what it
//! returned, and the models' rules.

use oer_chips_esp32s31_pac::Bits;
use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};
use std::vec::Vec;

use super::{
    configure_txdc_sar, prepare_txdc_calibration, restore_txdc_calibration, sample_ready,
    sample_sar, trigger_sar, write_reference,
};
use crate::{
    phy_blocks_mut,
    radio::{
        domain::PhyHardware,
        phy::{
            devices::{
                Comparator, Conversion, Measurement, PbusScript, PhyDevices, Samples, Sar,
                SarScript, TxDcMeasurement, TxDcScript, WifiBaseband,
            },
            registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
        },
    },
    system::owner::SharedPhyAccess,
};

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>>;

/// The models, the SAR and the TX DC measurement as `sar` and `tx_dc` say.
fn devices(sar: SarScript, tx_dc: TxDcScript) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.sar = Sar::new(sar);
    devices.tx_dc = TxDcMeasurement::new(tx_dc);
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
                w.set_sar_trigger(false);
            });
            fe.modify_power_detector_control(|w| {
                w.set_sar_trigger(true);
            });
        },
    );
}

#[test]
fn a_sample_is_one_read_of_its_word_and_readiness_one_of_its_own() {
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
                    w.set_bits_12_13_opaque(Bits::constant::<1>());
                });
        },
    );
}

#[test]
fn the_tx_dc_fields_are_read_then_set_and_restored_to_what_was_read() {
    // SOURCE: phy_txdc_cal_pwdet_init (pinned esp-phy-lib): the table's
    // low byte and the control's calibration field read, then 0xf0 and
    // 0x78; at the end the two read back and the SAR mode 3. The memory
    // reads all ones: what was read is 0xff each.
    same_accesses(
        u32::MAX,
        |hardware| {
            crate::radio::phy::temperature::acquire(hardware, || {}).expect("TSENS is idle");
            prepare_txdc_calibration(hardware).expect("no calibration is pending");
            restore_txdc_calibration(hardware).expect("the preparation is pending");
        },
        |hardware| {
            crate::radio::phy::temperature::acquire(hardware, || {}).expect("TSENS is idle");
            let fe = &mut phy_blocks_mut(hardware).phy_baseband_config_oracle.fe;
            let _table = fe.read_power_detector_table_1();
            let _control = fe.read_power_detector_control();
            fe.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0xf0);
            });
            fe.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0x78);
            });
            fe.modify_power_detector_table_1(|w| {
                w.set_bits_0_7_opaque(0xff);
            });
            fe.modify_power_detector_control(|w| {
                w.set_bits_4_11_opaque(0xff);
            });
            fe.modify_power_detector_sar_control_status(|w| {
                w.set_bits_12_13_opaque(Bits::constant::<3>());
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
                w.set_measurement_enable(true);
            });
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.set_measurement_start(false);
            });
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.set_measurement_start(true);
            });
            let _ready = fe.read_tx_dc_measurement_control_status();
            let _i = fe.read_tx_dc_measurement_control_status();
            let _q = fe.read_tx_dc_measurement_control_status();
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.set_measurement_enable(false);
            });
            fe.modify_tx_dc_measurement_control_status(|w| {
                w.set_measurement_start(false);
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
    (seen, log.answers().sar.conversions())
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
    assert_eq!(log.answers().sar.conversions(), 1);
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
                high_for: 1,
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
    assert_eq!(log.answers().tx_dc.measurements(), 1);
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
