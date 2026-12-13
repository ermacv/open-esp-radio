//! The Bluetooth TX power inside its level against the vendor's text
//! written out, over the same models, ready, never ready and with PBUS
//! busy. And the TX DC through the power detector's wrapper: the restore
//! slot's two fields prepared before the procedure and restored after it.

use oer_tools_test_journal::compare_runs;

use super::*;
use crate::{
    target_port::PhyTargetPortError,
    tx::{dc_power_detector::PhyTxDcPwdetParameters, power::PhyTxPowerParameters},
};

/// `run` over the chip's blocks of `log`, TSENS acquired: its result and
/// its record.
fn on<A: Answers, R>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&super::super::Stepping<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> R,
) -> (R, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = super::super::Stepping(log.time());
    let mut record = PhyRecord::CLEAN;
    let result = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&timer, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// The Bluetooth TX power's analog control, one operation, as the vendor
/// calls it.
fn control(
    timer: &super::super::Stepping<'_>,
    registers: &mut Hardware<'_, '_, Devices>,
    operation: oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation,
) -> Result<(), PhyTargetPortError> {
    oer_chips_esp32s31_hal::radio::phy::i2c::run_bluetooth_tx_power_control(
        registers,
        operation,
        crate::executor::wait::poll::observed(timer, crate::executor::wait::Polled::BusCommand),
    )
    .map(|_| ())
    .map_err(|_| PhyTargetPortError::HardwareEdgeTimedOut)
}

/// `phy_bt_tx_pwctrl_init` as the vendor's text runs it, written out: the
/// control's restore prepared and its calibration configured, the
/// environment entered, the forces, the four DC codes and the TX power;
/// then the control restored and the environment left. A fault skips the
/// rest of the body, not the two at the end.
fn vendor_power(
    timer: &super::super::Stepping<'_>,
    registers: &mut Hardware<'_, '_, Devices>,
    record: &mut PhyRecord,
) -> Result<
    Result<
        crate::calibration::bluetooth::PhyBluetoothTxPowerOutcome,
        crate::calibration::bluetooth::PhyBluetoothTxPowerFailure,
    >,
    PhyTargetPortError,
> {
    use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
    use crate::calibration::bluetooth::PhyBluetoothTxPowerFailure as Failure;
    use oer_chips_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation as Control;
    control(timer, registers, Control::PrepareRestore)?;
    control(timer, registers, Control::ConfigureCalibration)?;
    let mut body = || {
        crate::tx::calibration::enter_tx_calibration(
            timer,
            registers,
            ENVIRONMENT,
            record,
            WaitSite::TxCalibrationEnvironment,
        )
        .map_err(Failure::Calibration)?;
        let force = |registers: &mut Hardware<'_, '_, Devices>,
                     record: &mut PhyRecord,
                     point: PbusPoint,
                     value: u16| {
            let command = ForceTest::new(point, value);
            crate::analog::pbus::force(
                timer,
                registers,
                command,
                record,
                WaitSite::BluetoothTxPower,
            )
            .map_err(|_| Failure::PbusTimedOut(command))
        };
        force(
            registers,
            record,
            PbusPoint::new(Selector::RftxB, PbusPath::First),
            0x1c0 + 0x16,
        )?;
        force(
            registers,
            record,
            PbusPoint::new(Selector::Bb, PbusPath::Second),
            0,
        )?;
        let path = PbusPoint::new(Selector::Bb, PbusPath::First);
        let value = oer_chips_esp32s31_hal::radio::phy::pbus::read_result(registers, path);
        force(registers, record, path, value | 2)?;
        force(
            registers,
            record,
            PbusPoint::new(Selector::RftxA, PbusPath::Second),
            1 << 3,
        )?;
        force(
            registers,
            record,
            PbusPoint::new(Selector::DcoA, PbusPath::First),
            DCO[0],
        )?;
        force(
            registers,
            record,
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            DCO[1],
        )?;
        force(
            registers,
            record,
            PbusPoint::new(Selector::DcoA, PbusPath::Second),
            DCO[2],
        )?;
        force(
            registers,
            record,
            PbusPoint::new(Selector::DcoB, PbusPath::Second),
            DCO[3],
        )?;
        let mut place = crate::tx::power::PhyTxPowerOutcome::UNMEASURED;
        crate::tx::power::tx_power::<RomShortDelay, _>(
            timer,
            registers,
            &TX_POWER,
            crate::tx::power::PhyTxPowerMode::Bluetooth,
            &mut place,
            record,
            WaitSite::TxPower,
        )
        .map(|written| {
            crate::calibration::bluetooth::PhyBluetoothTxPowerOutcome::of(written.place())
        })
        .map_err(Failure::Calibration)
    };
    let body = body();
    let restored = control(timer, registers, Control::Restore);
    let exited = crate::tx::calibration::exit_tx_calibration::<RomShortDelay, _>(
        timer,
        registers,
        record,
        WaitSite::TxCalibrationEnvironment,
    );
    match body {
        Err(failure) => Ok(Err(failure)),
        Ok(outcome) => {
            restored?;
            Ok(exited.map_or(Ok(outcome), |fault| Err(Failure::Calibration(fault))))
        }
    }
}

/// The four DC codes the TX power programs.
const DCO: [u16; 4] = [0x101, 0x0ff, 0x102, 0x0fe];

const TX_POWER: PhyTxPowerParameters = PhyTxPowerParameters {
    environment: ENVIRONMENT,
    capacitance: [0x10, 0x11, 0x12, 0x13, 0x14, 0x15],
    initial_attenuation: 40,
    reference_codes: REFERENCE_CODES,
};

const TX_DC_PWDET: PhyTxDcPwdetParameters = PhyTxDcPwdetParameters {
    dco: [
        [0x100; 4],
        [0x101, 0x0ff, 0x102, 0x0fe],
        [0x0f8, 0x108, 0x0f9, 0x107],
    ],
};

/// The Bluetooth TX power inside its level is the vendor's text: ready,
/// never ready, and with PBUS busy from each of its first forty commands,
/// the same accesses in the same order, the same answer and the same
/// record. Its level's end (the control restored, then the environment
/// left) runs after a fault of the set-up and after a fault of the body as
/// after its end; the busy runs meet both.
#[test]
fn bluetooth_s_tx_power_is_the_vendor_s_text_with_its_level_s_end() {
    use crate::calibration::bluetooth::PhyBluetoothTxPowerFailure as Failure;
    let mut answers = std::vec::Vec::new();
    let runs = [(Conversion::After(0), IDLE), (Conversion::Never, IDLE)]
        .into_iter()
        .chain((0..40).map(|from| (Conversion::After(0), PbusScript::StuckFrom(from))));
    for (ready, pbus) in runs {
        let mut ours = None;
        let mut vendor = None;
        let difference = compare_runs(
            || devices(ready, pbus),
            |log| {
                ours = Some(on(log, |timer, registers, record| {
                    super::super::run(super::super::super::bluetooth::bluetooth_tx_power::<
                        RomShortDelay,
                        _,
                        _,
                    >(
                        timer, registers, record, TX_POWER, DCO
                    ))
                }));
            },
            |log| vendor = Some(on(log, vendor_power)),
        );
        assert_eq!(difference, None, "{ready:?} {pbus:?}");
        let (ours, ours_record) = ours.expect("ours ran");
        let (vendor, vendor_record) = vendor.expect("the vendor's ran");
        assert_eq!(ours, vendor, "{ready:?} {pbus:?}");
        assert_eq!(ours_record, vendor_record, "{ready:?} {pbus:?}");
        answers.push(ours);
    }
    assert!(matches!(answers[0], Ok(Ok(_))), "{:?}", answers[0]);
    assert!(
        matches!(answers[1], Ok(Err(Failure::Calibration(_)))),
        "{:?}",
        answers[1]
    );
    // The busy runs: a fault of the set-up (the environment's PBUS), a
    // fault of the body's forces, and of the TX power's.
    assert!(
        answers
            .iter()
            .any(|answer| matches!(answer, Ok(Err(Failure::PbusTimedOut(_))))),
        "{answers:?}"
    );
    assert!(
        answers
            .iter()
            .skip(2)
            .any(|answer| matches!(answer, Ok(Err(Failure::Calibration(_))))),
        "{answers:?}"
    );
}

/// The Bluetooth TX power with the analog bus's hosts busy from their
/// first command: the control's first operation runs out and the answer
/// is its edge's timeout; the level's end runs all the same (its guard is
/// made before the set-up's first write) and its restore runs out too. The
/// record keeps both, the control's site and the byte the last stopped at.
#[test]
fn a_bus_wait_of_the_bluetooth_control_that_runs_out_is_kept_in_the_record() {
    use oer_chips_esp32s31_hal::peripherals::analog_bus::model::{
        AnalogAsWritten, AnalogMaster, HostScript,
    };
    let mut models = devices(Conversion::After(0), IDLE);
    models.analog = AnalogMaster::new(HostScript::StuckFrom(0), AnalogAsWritten::new(0));
    let mut log = JournalLog::new(models);
    let (answer, record) = on(&mut log, |timer, registers, record| {
        super::super::run(super::super::super::bluetooth::bluetooth_tx_power::<
            RomShortDelay,
            _,
            _,
        >(timer, registers, record, TX_POWER, DCO))
    });
    assert_eq!(answer, Err(PhyTargetPortError::HardwareEdgeTimedOut));
    assert_eq!(record.count(), 2, "{record:?}");
    assert!(
        matches!(
            record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::BluetoothTxPowerControl, Transaction::AnalogBus(_)))
        ),
        "{record:?}"
    );
}

/// The TX power's level's take-down when both its parts fail: the
/// control's restore (no restore prepared: the slot refuses) and the
/// environment's exit (PBUS busy from its first command). The control's
/// refusal is the answer, the first of the two in the take-down's order;
/// the environment's fault is in the record all the same.
#[test]
fn the_power_level_s_take_down_answers_the_control_s_fault_first() {
    use super::super::super::bluetooth::{PowerControl, PowerFault};
    use crate::scope::Level as _;
    let mut log = JournalLog::new(devices(Conversion::After(0), PbusScript::StuckFrom(0)));
    let (answer, record) = on(&mut log, |timer, registers, record| {
        let mut level = PowerControl::<RomShortDelay, _, _> {
            timer,
            registers,
            record,
            environment: ENVIRONMENT,
            short: core::marker::PhantomData,
        };
        level.take_down()
    });
    assert!(matches!(answer, Some(PowerFault::Port(_))), "{answer:?}");
    assert_eq!(
        record.last().map(|wait| wait.site),
        Some(WaitSite::TxCalibrationEnvironment)
    );
}

/// The gain memory's publication between the force-TX/RX pair its nesting
/// asks for: at the outermost the hold before and the release after; one
/// level in, the publication and a hold after it (the vendor's count,
/// back to its nesting); two in, the publication alone.
#[test]
fn the_gain_s_publication_is_bracketed_as_its_nesting_asks() {
    use crate::analog::pbus::{ForceTxRx, PhyForceTxRxDepth};
    let image = crate::calibration::bluetooth::calculate_bluetooth_tx_gain(
        crate::calibration::bluetooth::PhyBluetoothTxGainParameters {
            seed: [0x0101_0101; 6],
            config: 0x0123,
            calibration_curve: [3, 4, 5],
            correction: -7,
            base: 0,
        },
    );
    let outermost = PhyForceTxRxDepth::OUTERMOST;
    for (depth, before, after) in [
        (outermost, Some(ForceTxRx::Hold), Some(ForceTxRx::Release)),
        (outermost.nested(), None, Some(ForceTxRx::Hold)),
        (outermost.nested().nested(), None, None),
    ] {
        let difference = compare_runs(
            || devices(Conversion::After(0), IDLE),
            |log| {
                let _ = on(log, |timer, registers, _| {
                    super::super::super::bluetooth::publish_gain::<RomShortDelay, _, _>(
                        timer, registers, &image, depth,
                    );
                });
            },
            |log| {
                let _ = on(log, |timer, registers, _| {
                    if let Some(force) = before {
                        crate::analog::pbus::force_txrx::<RomShortDelay, _>(
                            timer, registers, force,
                        );
                    }
                    crate::hardware::publish_bluetooth_tx_gain_memory(registers, &image);
                    if let Some(force) = after {
                        crate::analog::pbus::force_txrx::<RomShortDelay, _>(
                            timer, registers, force,
                        );
                    }
                });
            },
        );
        assert_eq!(difference, None, "{depth:?}");
    }
}

/// `phy_txdc_cal_pwdet_init`'s two fields around the procedure, ready
/// or not: the preparation before the procedure's first access, the
/// restore after its last. The two operations' values are the HAL's
/// (`power_detector`'s tests); the procedure between them is its own
/// subject (`order`).
///
/// SOURCE: phy_txdc_cal_pwdet_init (pinned esp-phy-lib).
#[test]
fn the_wrapper_prepares_the_slot_s_fields_and_restores_them() {
    for ready in [Conversion::After(0), Conversion::Never] {
        let mut wrapped = None;
        let difference = compare_runs(
            || devices(ready, IDLE),
            |log| {
                wrapped = Some(on(log, |timer, registers, record| {
                    let mut place =
                        crate::tx::dc_offset::TxDc::with_power_detector_rows(TX_DC_PWDET.dco);
                    super::super::super::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
                        timer,
                        registers,
                        &mut place,
                        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
                        &mut crate::tx::sar::Unwatched,
                        record,
                    )
                }));
            },
            |log| {
                let _vendor = on(log, |timer, registers, record| {
                    use oer_chips_esp32s31_hal::radio::phy::power_detector;
                    power_detector::prepare_txdc_calibration(registers)
                        .expect("no calibration is pending");
                    let mut place =
                        crate::tx::dc_offset::TxDc::with_power_detector_rows(TX_DC_PWDET.dco);
                    let _result = crate::tx::dc_power_detector::tx_dc_pwdet::<RomShortDelay, _, _>(
                        timer,
                        registers,
                        &mut place,
                        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
                        &mut crate::tx::sar::Unwatched,
                        record,
                        WaitSite::TxDcPowerDetector,
                    );
                    power_detector::restore_txdc_calibration(registers)
                        .expect("the preparation is pending");
                });
            },
        );
        assert_eq!(difference, None, "{ready:?}");
        let (result, record) = wrapped.expect("the wrapper ran");
        match ready {
            Conversion::Never => {
                assert_eq!(result, Ok(Err(PhyFault::SarReady)));
                assert_eq!(
                    record.last().map(|wait| wait.site),
                    Some(WaitSite::TxDcPowerDetectorSearch)
                );
            }
            Conversion::After(_) => assert!(matches!(result, Ok(Ok(_))), "{result:?}"),
        }
    }
}

/// The slot refuses a preparation without the temperature sensor held:
/// the wrapper answers the slot's refusal, before any write.
#[test]
fn the_slot_s_refusal_is_the_wrapper_s_answer_before_any_write() {
    let mut log = JournalLog::new(devices(Conversion::After(0), IDLE));
    let memories = RadioMemories::new(&mut log, 0);
    let timer = super::super::Stepping(log.time());
    let mut record = PhyRecord::CLEAN;
    let mut place = crate::tx::dc_offset::TxDc::with_power_detector_rows(TX_DC_PWDET.dco);
    let result = with_hardware(&log, memories, |hardware| {
        super::super::super::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
            &timer,
            hardware,
            &mut place,
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
            &mut crate::tx::sar::Unwatched,
            &mut record,
        )
    })
    .expect("each memory holds its block's window");
    assert_eq!(result, Err(PhyTargetPortError::HardwareInvariant));
    assert_eq!(record, PhyRecord::CLEAN);
    assert!(
        log.accesses()
            .iter()
            .all(|access| access.direction != oer_tools_test_journal::Direction::Write)
    );
}
