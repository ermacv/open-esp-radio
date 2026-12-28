//! The Bluetooth TX power inside its level against the vendor's text
//! written out, over the same models, ready, never ready and with PBUS
//! busy. And the TX DC through the power detector's level: its two fields
//! set before the procedure and written back to the registration's values
//! after it.

use oer_portable_machine_model::compare_runs;

use super::*;
use crate::{target_port::PhyFault, tx::power::PhyTxPowerParameters};

/// `run` over the chip's blocks of `log`, TSENS acquired: its result and
/// its record.
fn on<A: Answers, R>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(
        &oer_portable_machine_model::JournalLog<A>,
        &mut Hardware<'_, '_, A>,
        &mut PhyRecord,
    ) -> R,
) -> (R, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let mut record = PhyRecord::CLEAN;
    let result = with_sensed_hardware(log, memories, |hardware| run(log, hardware, &mut record))
        .expect("each memory holds its block's window");
    (result, record)
}

/// The Bluetooth TX power's analog control, one operation, as the vendor
/// calls it.
fn control(
    timer: &oer_portable_machine_model::JournalLog<Devices>,
    registers: &mut Hardware<'_, '_, Devices>,
    operation: oer_soc_espressif_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation,
) -> Result<(), PhyFault> {
    oer_soc_espressif_esp32s31_hal::radio::phy::i2c::run_bluetooth_tx_power_control(
        registers,
        operation,
        crate::wait::poll::observed(timer, crate::wait::Polled::BusCommand),
    )
    .map_err(|_| PhyFault)
}

/// `phy_bt_tx_pwctrl_init` as ours runs it, written out: the control's
/// calibration configured, the environment entered, the forces, the four
/// DC codes and the TX power; then the control written back to the
/// registration's value and the environment left. A fault skips the rest
/// of the body, not the two at the end. (The vendor reads the control's
/// bytes first to write them back: its pair in `tools/vendor/run` holds
/// that difference.)
fn vendor_power(
    timer: &oer_portable_machine_model::JournalLog<Devices>,
    registers: &mut Hardware<'_, '_, Devices>,
    record: &mut PhyRecord,
) -> Result<crate::calibration::bluetooth::PhyBluetoothTxPowerOutcome, PhyFault> {
    use oer_ip_espressif_fe_block::{
        pbus::{ForceTest, PbusPoint},
        registers::pbus_command::{Path as PbusPath, Selector},
    };
    use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::BluetoothTxPowerControlOperation as Control;
    control(timer, registers, Control::ConfigureCalibration)?;
    let mut body = || {
        crate::tx::calibration::enter_tx_calibration(
            timer,
            registers,
            ENVIRONMENT,
            record,
            WaitSite::BluetoothTxPowerEnvironment,
        )?;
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
        let value = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(registers).read_result(path);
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
        crate::tx::power::tx_power::<_>(
            timer,
            registers,
            &TX_POWER,
            crate::tx::power::PhyTxPowerMode::Bluetooth,
            &mut place,
            record,
            WaitSite::BluetoothTxPowerConversion,
        )
        .map(|written| {
            crate::calibration::bluetooth::PhyBluetoothTxPowerOutcome::of(written.place())
        })
    };
    let body = body();
    let restored = control(
        timer,
        registers,
        Control::Restore {
            registration: REGISTRATION,
        },
    );
    let exited = crate::tx::calibration::exit_tx_calibration::<_>(
        timer,
        registers,
        record,
        WaitSite::BluetoothTxPowerEnvironment,
    );
    let outcome = body?;
    restored?;
    exited.map(|()| outcome)
}

/// The registration's byte of the four control registers.
const REGISTRATION: u8 = 0x25;

/// The four DC codes the TX power programs.
const DCO: [u16; 4] = [0x101, 0x0ff, 0x102, 0x0fe];

const TX_POWER: PhyTxPowerParameters = PhyTxPowerParameters {
    environment: ENVIRONMENT,
    capacitance: crate::tx::calibration::TxCapacitances::of([0, 1, 2, 3, 4, 5]),
    initial_attenuation: crate::tx::calibration::ToneAttenuation::from_quarters(40),
    reference_codes: crate::ReferenceCodes::halfwords(REFERENCE_CODES),
};

const TX_DC_PWDET: [crate::TransmitDcPoints; 3] = [
    crate::TransmitDcPoints::MIDDLE,
    crate::TransmitDcPoints::of([0x101, 0x0ff, 0x102, 0x0fe]),
    crate::TransmitDcPoints::of([0x0f8, 0x108, 0x0f9, 0x107]),
];

/// The Bluetooth TX power inside its level is the vendor's text: ready,
/// never ready, and with PBUS busy from each of its first forty commands,
/// the same accesses in the same order, the same answer and the same
/// record. Its level's end (the control restored, then the environment
/// left) runs after a fault of the set-up and after a fault of the body as
/// after its end; the busy runs meet both.
#[test]
fn bluetooth_s_tx_power_is_the_vendor_s_text_with_its_level_s_end() {
    use crate::record::Cause;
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
                    super::super::super::bluetooth::bluetooth_tx_power::<_, _>(
                        timer,
                        registers,
                        record,
                        TX_POWER,
                        crate::analog::i2c::FilterCode::new(REGISTRATION),
                        crate::TransmitDcPoints::of(DCO),
                    )
                }));
            },
            |log| vendor = Some(on(log, vendor_power)),
        );
        assert_eq!(difference, None, "{ready:?} {pbus:?}");
        let (ours, ours_record) = ours.expect("ours ran");
        let (vendor, vendor_record) = vendor.expect("the vendor's ran");
        assert_eq!(ours, vendor, "{ready:?} {pbus:?}");
        assert_eq!(ours_record, vendor_record, "{ready:?} {pbus:?}");
        answers.push((ours, ours_record.last_cause()));
    }
    assert!(matches!(answers[0], (Ok(_), None)), "{:?}", answers[0]);
    assert_eq!(
        answers[1],
        (
            Err(PhyFault),
            Some((WaitSite::BluetoothTxPowerConversion, Cause::SarReady))
        )
    );
    // The busy runs: every one ends in the environment's exit, whose PBUS
    // is busy too, so the record's last wait is the exit's whether the
    // set-up or the body's forces ran out first; the run-for-run equality
    // with the vendor's record above holds which.
    let failed: std::vec::Vec<_> = answers
        .iter()
        .skip(2)
        .filter(|(answer, _)| matches!(answer, Err(PhyFault)))
        .collect();
    assert!(!failed.is_empty(), "{answers:?}");
    assert!(
        failed
            .iter()
            .all(|(_, last)| *last == Some((WaitSite::BluetoothTxPowerEnvironment, Cause::Pbus))),
        "{failed:?}"
    );
}

/// The Bluetooth TX power with the analog bus's hosts busy from their
/// first command: the control's first operation runs out and the answer
/// is the fault; the level's end runs all the same (its guard is
/// made before the set-up's first write) and its restore runs out too. The
/// record keeps both, the control's site and the byte the last stopped at.
#[test]
fn a_bus_wait_of_the_bluetooth_control_that_runs_out_is_kept_in_the_record() {
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::{
        AnalogAsWritten, AnalogMaster, HostScript,
    };
    let mut models = devices(Conversion::After(0), IDLE);
    models.analog = AnalogMaster::new(
        HostScript::StuckFrom(0),
        AnalogAsWritten::behind_the_sensor_s_power_on(),
    );
    let mut log = JournalLog::new(models);
    let (answer, record) = on(&mut log, |timer, registers, record| {
        super::super::super::bluetooth::bluetooth_tx_power::<_, _>(
            timer,
            registers,
            record,
            TX_POWER,
            crate::analog::i2c::FilterCode::new(REGISTRATION),
            crate::TransmitDcPoints::of(DCO),
        )
    });
    assert_eq!(answer, Err(PhyFault));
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
/// control's write-back (the analog bus's hosts busy from their first
/// command) and the environment's exit (PBUS busy from its first command).
/// The control's fault does not stop the exit: the record counts one wait
/// more than the exit's alone, the exit's last, and the answer is the
/// fault. With the control's fault alone (PBUS idle) the answer is the
/// fault still, and the record's one wait is the control's.
#[test]
fn the_power_level_s_take_down_runs_the_exit_after_the_control_s_fault() {
    use super::super::super::bluetooth::BluetoothTxPowerLevel;
    use crate::scope::Level as _;
    use oer_portable_machine_model::host_idle::HostIdle;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::{
        AnalogAsWritten, AnalogMaster, HostScript,
    };
    let take_down = |control: HostScript, pbus: PbusScript| {
        let mut models = devices(Conversion::After(0), pbus);
        models.analog = AnalogMaster::new(control, AnalogAsWritten::behind_the_sensor_s_power_on());
        let mut log = JournalLog::new(models);
        on(&mut log, |timer, registers, record| {
            let mut level = BluetoothTxPowerLevel::<_, _> {
                timer,
                registers,
                record,
                environment: ENVIRONMENT,
                registration: crate::analog::i2c::FilterCode::new(REGISTRATION),
            };
            level.take_down()
        })
    };
    let (exit_alone, exit_record) = take_down(
        HostScript::Idle(HostIdle::AtFirstRead),
        PbusScript::StuckFrom(0),
    );
    let (answer, record) = take_down(HostScript::StuckFrom(0), PbusScript::StuckFrom(0));
    let (control_alone, control_record) = take_down(
        HostScript::StuckFrom(0),
        PbusScript::Idle(HostIdle::AtFirstRead),
    );
    assert_eq!(control_alone, Err(PhyFault));
    assert_eq!(control_record.count(), 1, "{control_record:?}");
    assert_eq!(
        control_record.last().map(|wait| wait.site),
        Some(WaitSite::BluetoothTxPowerControl)
    );
    assert_eq!(exit_alone, Err(PhyFault));
    assert_eq!(answer, Err(PhyFault));
    assert_eq!(record.count(), exit_record.count() + 1, "{record:?}");
    assert_eq!(record.last(), exit_record.last());
    assert_eq!(
        record.last().map(|wait| wait.site),
        Some(WaitSite::BluetoothTxPowerEnvironment)
    );
}

/// The TX power's level whose set-up meets PBUS busy at its first command
/// alone (the environment's entry), longer than the command's wait: the
/// set-up's fault is the answer and the record's one wait, at the
/// environment's site; the take-down runs (the control written back, the
/// environment left over PBUS idle again) and adds no wait. PBUS holds then
/// what the exit forces, its first command too, though the one before it
/// never ended.
#[test]
fn a_set_up_s_pbus_fault_is_recorded_at_the_environment_s_site() {
    use crate::record::Cause;
    let busy = oer_portable_time_values::Duration::from_micros(30);
    let mut log = JournalLog::new(devices(
        Conversion::After(0),
        PbusScript::BusyAfter { command: 0, busy },
    ));
    let (answer, record) = on(&mut log, |timer, registers, record| {
        super::super::super::bluetooth::bluetooth_tx_power::<_, _>(
            timer,
            registers,
            record,
            TX_POWER,
            crate::analog::i2c::FilterCode::new(REGISTRATION),
            crate::TransmitDcPoints::of(DCO),
        )
    });
    assert_eq!(answer, Err(PhyFault));
    assert_eq!(record.count(), 1, "{record:?}");
    assert_eq!(
        record.last_cause(),
        Some((WaitSite::BluetoothTxPowerEnvironment, Cause::Pbus))
    );
    let pbus = &log.answers().fe.pbus;
    for (selector, path, value) in work_forces() {
        assert_eq!(
            pbus.forced(selector, path),
            Some(value),
            "{selector:?} {path:?}"
        );
    }
}

/// The gain memory's publication between the force-TX/RX pair its nesting
/// asks for: at the outermost the hold before and the release after; one
/// level in, the publication and a hold after it (the vendor's count,
/// back to its nesting); two in, the publication alone.
#[test]
fn the_gain_s_publication_is_bracketed_as_its_nesting_asks() {
    use crate::analog::pbus::ForceTxRxDepth;
    let image = crate::tx::gain::Image {
        seed: [crate::TransmitDcPoints::of([0x0101; 4]); 3],
        gains: crate::calibration::bluetooth::calculate_bluetooth_tx_gain(
            crate::calibration::bluetooth::BluetoothTxGainRequest {
                curve: crate::GainCurve::quarters([3, 4, 5]),
                adjustment: crate::GainAdjustment::new(-7),
                base: crate::tx::gain::GainBase::ZERO,
            },
        ),
        config: crate::IqCorrection::new(2, 35),
    };
    for depth in [
        ForceTxRxDepth::Outermost,
        ForceTxRxDepth::Outermost.nested(),
        ForceTxRxDepth::Outermost.nested().nested(),
    ] {
        let difference = compare_runs(
            || devices(Conversion::After(0), IDLE),
            |log| {
                let _ = on(log, |timer, registers, _| {
                    super::super::super::bluetooth::publish_gain::<_, _>(
                        timer, registers, &image, depth,
                    );
                });
            },
            |log| {
                let _ = on(log, |timer, registers, _| {
                    use crate::journal_runs::{PairCall, vendor_count, vendor_force_txrx_off};
                    let mut count = vendor_count(depth);
                    vendor_force_txrx_off(timer, registers, &mut count, PairCall::Enter);
                    crate::hardware::publish_bluetooth_tx_gain_memory(registers, &image);
                    vendor_force_txrx_off(timer, registers, &mut count, PairCall::Leave);
                });
            },
        );
        assert_eq!(difference, None, "{depth:?}");
    }
}

/// The observer is told every conversion of the search with what a watcher of its own sees of
/// it, ready or not: the stand's case `tracked` judges by what the observer counts.
#[test]
fn an_observer_is_told_every_conversion_of_the_search() {
    use crate::wait::{PollSpan, Seen};
    /// What was told of each conversion.
    #[derive(Default)]
    struct Kept(std::vec::Vec<(PollSpan, u32, Seen)>);
    impl crate::PhyObserver for Kept {
        fn tx_sar_wait(&mut self, elapsed: PollSpan, observations: u32, ready: Seen) {
            self.0.push((elapsed, observations, ready));
        }
    }
    impl crate::tx::sar::Watch for Kept {
        const WATCHES: bool = true;
        fn conversion(&mut self, readiness: crate::tx::sar::Readiness) {
            let crate::tx::sar::Readiness {
                elapsed,
                observations,
                ready,
            } = readiness;
            self.0.push((elapsed, observations, ready));
        }
    }
    fn searched(ready: Conversion, watch: &mut impl crate::tx::sar::Watch) {
        let mut log = JournalLog::new(devices(ready, IDLE));
        let _ended = on(&mut log, |timer, registers, record| {
            let mut place = crate::tx::dc_offset::TxDc::with_power_detector_rows(TX_DC_PWDET);
            super::super::super::calibration::tx_dc_pwdet::<_, _>(
                timer,
                registers,
                &mut place,
                crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
                watch,
                record,
            )
            .map(|_| ())
        });
    }
    for (ready, seen) in [
        (Conversion::After(3), Seen::Ready),
        (Conversion::Never, Seen::NotReady),
    ] {
        let mut watched = Kept::default();
        searched(ready, &mut watched);
        let mut observer = Kept::default();
        let slot = super::super::super::ObserverSlot::new(&mut observer);
        searched(
            ready,
            &mut super::super::super::calibration::Conversions(&slot),
        );
        assert_eq!(observer.0, watched.0, "{ready:?}");
        assert_eq!(watched.0.last().map(|told| told.2), Some(seen));
    }
}

/// `phy_txdc_cal_pwdet_init`'s two fields around the procedure, ready
/// or not: the level's set-up before the procedure's first access, its
/// take-down after its last, on the failure's way out too. The two
/// operations' values are the HAL's (`power_detector`'s tests); the
/// procedure between them is its own subject (`order`); the vendor's
/// reads of the two fields are its pair's (`tools/vendor/run`).
///
/// SOURCE: phy_txdc_cal_pwdet_init (pinned esp-phy-lib).
#[test]
fn the_level_sets_the_fields_and_writes_them_back() {
    for ready in [Conversion::After(0), Conversion::Never] {
        let mut wrapped = None;
        let difference = compare_runs(
            || devices(ready, IDLE),
            |log| {
                wrapped = Some(on(log, |timer, registers, record| {
                    let mut place =
                        crate::tx::dc_offset::TxDc::with_power_detector_rows(TX_DC_PWDET);
                    super::super::super::calibration::tx_dc_pwdet::<_, _>(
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
                    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
                        .apply_txdc_power_detector_calibration();
                    let mut place =
                        crate::tx::dc_offset::TxDc::with_power_detector_rows(TX_DC_PWDET);
                    let _result = crate::tx::dc_power_detector::tx_dc_pwdet::<_, _>(
                        timer,
                        registers,
                        &mut place,
                        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
                        &mut crate::tx::sar::Unwatched,
                        record,
                        WaitSite::TxDcPowerDetector,
                    );
                    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(registers)
                        .restore_txdc_power_detector();
                });
            },
        );
        assert_eq!(difference, None, "{ready:?}");
        let (result, record) = wrapped.expect("the level ran");
        match ready {
            Conversion::StuckFrom(_) | Conversion::Never => {
                assert_eq!(result, Err(PhyFault));
                assert_eq!(
                    record.last_cause(),
                    Some((
                        WaitSite::TxDcPowerDetectorSearch,
                        crate::record::Cause::SarReady
                    ))
                );
            }
            Conversion::After(_) => assert!(result.is_ok(), "{result:?}"),
        }
    }
}
