//! The measurement of the transmitter's DC offset on the journal of register accesses, over its model.

use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
    transmit_dc_offset::OffsetReads,
};
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_ip_espressif_fe_model::{
    power_detector::SarScript,
    transmit_dc_offset::{Comparator, TxDcScript},
};
use oer_portable_machine_model::{JournalLog, RunDuration};
use oer_portable_time_values::Duration;

use super::on_journal::{devices, on_journal, quiet, same};

#[test]
fn a_tx_dc_measurement_sets_enable_then_pulses_start_and_its_clear_drops_both() {
    // SOURCE(esp32s31): ROM_REV0_PHY_TXDC_CAL: the enable set, the start cleared then
    // set; the ready flag one read, the I then the Q comparator a read
    // each; the enable then the start cleared.
    same(
        quiet,
        0,
        |hardware| {
            hardware.baseband.trigger_tx_dc_measurement();
            let _ready = hardware.baseband.tx_dc_measurement_is_ready();
            let _comparators = hardware.baseband.sample_tx_dc_comparators();
            hardware.baseband.clear_tx_dc_measurement();
        },
        |hardware| {
            let fe = &mut hardware.baseband;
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

/// A cycling comparator is high while the reads before it, modulo its
/// period, lie in its window.
#[test]
fn a_cycling_comparator_is_high_within_its_window() {
    let mut log = JournalLog::new(devices(
        SarScript::QUIET,
        TxDcScript {
            ready: Readiness::AtFirstRead,
            i: Comparator::Cycling {
                every: 4,
                from: 1,
                until: 3,
            },
            q: Comparator::Constant(false),
        },
    ));
    let seen = on_journal(&mut log, 0, |hardware| {
        [0; 6].map(|_: u8| hardware.baseband.sample_tx_dc_comparators().i == OffsetReads::High)
    });
    // The comparators' two reads a sample: the I comparator's is the first
    // of each pair, after 0, 2, 4, 6, 8 and 10 reads.
    assert_eq!(seen, [false, true, false, true, false, true]);
}

/// A comparator of the codes answers by the first paths' last ones, once a measurement began: low before.
#[test]
fn a_comparator_turns_at_the_code_that_cancels_its_offset() {
    let mut log = JournalLog::new(devices(
        SarScript::QUIET,
        TxDcScript {
            i: Comparator::OfDcos(|[a, _]| a > 5),
            q: Comparator::OfDcos(|[_, b]| b < 5),
            ..TxDcScript::QUIET
        },
    ));
    let seen = on_journal(&mut log, 0, |hardware| {
        let forced = |hardware: &mut super::on_journal::FrontEnd<'_, _>, selector, path, code| {
            hardware
                .pbus
                .publish_command(ForceTest::new(PbusPoint::new(selector, path), code));
            // The transaction bit rises with the next command.
            hardware.pbus.clear_transaction();
            let read = hardware.baseband.sample_tx_dc_comparators();
            [read.i, read.q].map(|reads| reads == OffsetReads::High)
        };
        let before = forced(hardware, Selector::DcoA, PbusPath::First, 6);
        hardware.baseband.trigger_tx_dc_measurement();
        [
            before,
            forced(hardware, Selector::DcoB, PbusPath::First, 5),
            forced(hardware, Selector::DcoA, PbusPath::Second, 1),
            forced(hardware, Selector::DcoA, PbusPath::First, 5),
        ]
    });
    assert_eq!(
        seen,
        [[false, false], [true, false], [true, false], [false, false]]
    );
}

#[test]
fn a_measurement_reads_ready_and_its_comparators_as_its_script_says() {
    let mut log = JournalLog::new(devices(
        SarScript::QUIET,
        TxDcScript {
            ready: Readiness::After(Duration::from_micros(1)),
            i: Comparator::Constant(true),
            q: Comparator::Cycling {
                every: 3,
                from: 0,
                until: 1,
            },
        },
    ));
    let seen = on_journal(&mut log, 0, |hardware| {
        let before = hardware.baseband.tx_dc_measurement_is_ready();
        hardware.baseband.trigger_tx_dc_measurement();
        let ready = [(); 2].map(|()| {
            let ready = hardware.baseband.tx_dc_measurement_is_ready();
            hardware.time.advance(RunDuration::from_micros(1));
            ready
        });
        // Reads 3 and 4 of the word, then 5 and 6.
        let comparators = [
            hardware.baseband.sample_tx_dc_comparators(),
            hardware.baseband.sample_tx_dc_comparators(),
        ]
        .map(|read| [read.i, read.q].map(|reads| reads == OffsetReads::High));
        (before, ready, comparators)
    });
    assert_eq!(seen, (false, [false, true], [[true, false], [true, true]]));
    assert_eq!(log.answers().tx_dc.measurements(), 1);
    let mut never = JournalLog::new(devices(
        SarScript::QUIET,
        TxDcScript {
            ready: Readiness::Never,
            ..TxDcScript::QUIET
        },
    ));
    let ready = on_journal(&mut never, 0, |hardware| {
        hardware.baseband.trigger_tx_dc_measurement();
        [0; 3].map(|_: u8| hardware.baseband.tx_dc_measurement_is_ready())
    });
    assert_eq!(ready, [false; 3]);
}
