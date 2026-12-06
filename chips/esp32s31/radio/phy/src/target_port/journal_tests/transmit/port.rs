//! Each transmit action a parent hands the port, run through it: the
//! procedure the action names, in the action's mode and at the action's
//! site, against the procedure called directly with that mode and site,
//! over the same models, ready and never ready. And the TX DC through the
//! power detector's wrapper: the restore slot's two fields prepared before
//! the procedure and restored after it.

use oer_tools_test_journal::compare_runs;

use super::*;
use crate::{
    calibration::{
        baseband::{PhyBbExternalBinding, PhyBbInitCompletion},
        bluetooth::{
            PhyBluetoothTxGainInitCompletion, PhyBluetoothTxGainInitExternalBinding,
            PhyBluetoothTxPowerCompletion, PhyBluetoothTxPowerExternalBinding,
        },
    },
    target_port::{NoopPhyTargetObserver, PhyTargetPortError, TargetCompleter},
    tx::{
        calibration::PhyTxCapParameters, dc_offset::PhyTxDcParameters,
        dc_power_detector::PhyTxDcPwdetParameters, power::PhyTxPowerParameters,
        power_detector::PhyPwdetParameters,
    },
};

/// The journal's hardware runs no step machine: no transmit action of
/// the port advances one, and one that did would fail its binding.
impl<A: Answers> crate::executor::step::Registers for Hardware<'_, '_, A> {
    fn advance<
        D: crate::executor::wait::PhyShortDelay,
        C: oer_portable_clock::Clock
            + oer_portable_settle::SettleCounter
            + crate::executor::wait::WaitTally,
    >(
        &mut self,
        _job: &mut crate::executor::step::Job<'_>,
        _clock: &C,
        _now: oer_portable_time::Instant,
    ) -> crate::executor::step::Step {
        crate::executor::step::Step::Failure(crate::executor::step::Failure::Binding)
    }
}

/// `run` over the chip's blocks of `log`, TSENS acquired: its result and
/// its record.
fn on<A: Answers, R>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(&super::super::Stepping<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> R,
) -> (R, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = super::super::Stepping(log.time());
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&timer, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// `binding` through the port's baseband completion.
fn through_port<A: Answers>(
    log: &mut JournalLog<A>,
    binding: PhyBbExternalBinding,
) -> (Result<PhyBbInitCompletion, PhyTargetPortError>, PhyRecord) {
    on(log, |timer, registers, record| {
        super::super::run(
            TargetCompleter::<RomShortDelay, _>::new(timer).complete_baseband(
                binding,
                &mut (),
                registers,
                &mut NoopPhyTargetObserver,
                record,
            ),
        )
    })
}

/// The port's run of `binding` against `direct`'s, each on a journal of
/// its own, ready, never ready and with PBUS busy from its first command:
/// the same accesses in the same order, the same record and the same
/// completion; over the models `site` names, the record's fault at its
/// site.
fn same_as_direct<C: core::fmt::Debug + PartialEq>(
    binding: impl Fn() -> PhyBbExternalBinding,
    completion: impl Fn(PhyBbInitCompletion) -> Option<C>,
    direct: impl Fn(&super::super::Stepping<'_>, &mut Hardware<'_, '_, Devices>, &mut PhyRecord) -> C,
    site: Site,
) {
    for (ready, pbus) in [
        (Conversion::After(0), IDLE),
        (Conversion::Never, IDLE),
        (Conversion::After(0), PbusScript::StuckFrom(0)),
    ] {
        let mut ported = None;
        let mut directly = None;
        let difference = compare_runs(
            || devices(ready, pbus),
            |log| ported = Some(through_port(log, binding())),
            |log| directly = Some(on(log, &direct)),
        );
        assert_eq!(difference, None, "{ready:?} {pbus:?}");
        let (ported, port_record) = ported.expect("the port ran");
        let (directly, direct_record) = directly.expect("the procedure ran");
        assert_eq!(
            ported.map(&completion),
            Ok(Some(directly)),
            "{ready:?} {pbus:?}"
        );
        assert_eq!(port_record, direct_record, "{ready:?} {pbus:?}");
        let at = match (site, ready, pbus) {
            (Site::NeverReady(at), Conversion::Never, _) => Some(at),
            (Site::PbusBusy(at), _, PbusScript::StuckFrom(_)) => Some(at),
            _ => None,
        };
        if let Some(at) = at {
            assert_eq!(port_record.last().map(|wait| wait.site), Some(at));
        }
    }
}

/// The answers whose fault shows a procedure's own site, and the site.
#[derive(Clone, Copy)]
enum Site {
    /// A conversion never ready.
    NeverReady(WaitSite),
    /// PBUS busy from its first command.
    PbusBusy(WaitSite),
}

const TX_DC: PhyTxDcParameters = PhyTxDcParameters {
    pbus_rx_path_value: 0x21,
};

const PWDET: PhyPwdetParameters = PhyPwdetParameters {
    already_calibrated: false,
    pbus_tx_path_value: ENVIRONMENT.pbus_tx_path_value,
    pbus_rx_path_value: ENVIRONMENT.pbus_rx_path_value,
    dco: ENVIRONMENT.dco,
    clear_tone_after_ready: true,
    reference_codes: REFERENCE_CODES,
};

const TX_CAP: PhyTxCapParameters = PhyTxCapParameters {
    crystal_selector: 0,
    environment: ENVIRONMENT,
    clear_tone_after_ready: true,
    reference_codes: REFERENCE_CODES,
    power_offset: 3,
    initial_attenuation: 40,
};

const TX_POWER: PhyTxPowerParameters = PhyTxPowerParameters {
    already_calibrated: false,
    crystal_selector: 0,
    environment: ENVIRONMENT,
    capacitance: [0x10, 0x11, 0x12, 0x13, 0x14, 0x15],
    target_adjustment: 4,
    power_offset: 3,
    initial_attenuation: 40,
    clear_tone_after_ready: true,
    reference_codes: REFERENCE_CODES,
};

const TX_DC_PWDET: PhyTxDcPwdetParameters = PhyTxDcPwdetParameters {
    dco: [
        [0x100; 4],
        [0x101, 0x0ff, 0x102, 0x0fe],
        [0x0f8, 0x108, 0x0f9, 0x107],
    ],
    clear_tone_after_ready: true,
};

/// The baseband's TX DC is Wi-Fi's, at the TX DC offset's site.
#[test]
fn the_baseband_s_tx_dc_is_wi_fi_s() {
    same_as_direct(
        || PhyBbExternalBinding::TxDc(TX_DC),
        |completion| match completion {
            PhyBbInitCompletion::TxDc(result) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            crate::tx::dc_offset::tx_dc::<RomShortDelay, _>(
                timer,
                registers,
                TX_DC,
                crate::tx::dc_offset::PhyTxDcMode::Wifi,
                record,
                WaitSite::TxDcOffset,
            )
        },
        Site::NeverReady(WaitSite::TxDcOffset),
    );
}

/// The baseband's power detector codes, at the power detector's site.
#[test]
fn the_baseband_s_power_detector_runs_at_its_site() {
    same_as_direct(
        || PhyBbExternalBinding::Pwdet(PWDET),
        |completion| match completion {
            PhyBbInitCompletion::Pwdet(result) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            crate::tx::power_detector::pwdet::<RomShortDelay, _>(
                timer,
                registers,
                PWDET,
                record,
                WaitSite::TxPowerDetector,
            )
        },
        Site::NeverReady(WaitSite::TxPowerDetector),
    );
}

/// The baseband's TX capacitance, at its site.
#[test]
fn the_baseband_s_tx_capacitance_runs_at_its_site() {
    same_as_direct(
        || PhyBbExternalBinding::TxCap(TX_CAP),
        |completion| match completion {
            PhyBbInitCompletion::TxCap(result) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            crate::tx::calibration::tx_cap::<RomShortDelay, _>(
                timer,
                registers,
                TX_CAP,
                record,
                WaitSite::TxCap,
            )
        },
        Site::NeverReady(WaitSite::TxCap),
    );
}

/// The baseband's TX power is Wi-Fi's, at the TX power's site.
#[test]
fn the_baseband_s_tx_power_is_wi_fi_s() {
    same_as_direct(
        || PhyBbExternalBinding::TxPower(TX_POWER),
        |completion| match completion {
            PhyBbInitCompletion::TxPower(result) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            crate::tx::power::tx_power::<RomShortDelay, _>(
                timer,
                registers,
                TX_POWER,
                crate::tx::power::PhyTxPowerMode::Wifi,
                record,
                WaitSite::TxPower,
            )
        },
        Site::NeverReady(WaitSite::TxPower),
    );
}

/// The baseband's TX DC through the power detector is Wi-Fi's, in the
/// wrapper's slot.
#[test]
fn the_baseband_s_tx_dc_through_the_power_detector_is_wi_fi_s() {
    same_as_direct(
        || PhyBbExternalBinding::TxDcPwdet(TX_DC_PWDET),
        |completion| match completion {
            PhyBbInitCompletion::TxDcPwdet(result) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            super::super::super::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
                timer,
                registers,
                TX_DC_PWDET,
                crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
                &mut crate::tx::sar::Unwatched,
                record,
            )
            .expect("the slot holds the fields")
        },
        Site::PbusBusy(WaitSite::TxDcPowerDetector),
    );
}

/// Bluetooth's TX DC is Bluetooth's, with its TX path, at the TX DC
/// offset's site.
#[test]
fn bluetooth_s_tx_dc_is_bluetooth_s_with_its_path() {
    same_as_direct(
        || {
            PhyBbExternalBinding::BluetoothTxGain(PhyBluetoothTxGainInitExternalBinding::TxDc {
                parameters: TX_DC,
                tx_path_value: 5,
            })
        },
        |completion| match completion {
            PhyBbInitCompletion::BluetoothTxGain(PhyBluetoothTxGainInitCompletion::TxDc(
                result,
            )) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            crate::tx::dc_offset::tx_dc::<RomShortDelay, _>(
                timer,
                registers,
                TX_DC,
                crate::tx::dc_offset::PhyTxDcMode::Bluetooth { tx_path_value: 5 },
                record,
                WaitSite::TxDcOffset,
            )
        },
        Site::NeverReady(WaitSite::TxDcOffset),
    );
}

/// Bluetooth's TX power is Bluetooth's, at its tone, at the TX power's
/// site.
#[test]
fn bluetooth_s_tx_power_is_bluetooth_s_at_its_tone() {
    same_as_direct(
        || {
            PhyBbExternalBinding::BluetoothTxGain(PhyBluetoothTxGainInitExternalBinding::TxPower(
                PhyBluetoothTxPowerExternalBinding::Calibration {
                    parameters: TX_POWER,
                    tone_selector: 0x40,
                },
            ))
        },
        |completion| match completion {
            PhyBbInitCompletion::BluetoothTxGain(PhyBluetoothTxGainInitCompletion::TxPower(
                PhyBluetoothTxPowerCompletion::Calibration(result),
            )) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            crate::tx::power::tx_power::<RomShortDelay, _>(
                timer,
                registers,
                TX_POWER,
                crate::tx::power::PhyTxPowerMode::Bluetooth {
                    tone_selector: 0x40,
                },
                record,
                WaitSite::TxPower,
            )
        },
        Site::NeverReady(WaitSite::TxPower),
    );
}

/// Bluetooth's TX DC through the power detector is Bluetooth's, with its
/// TX path, in the wrapper's slot.
#[test]
fn bluetooth_s_tx_dc_through_the_power_detector_is_bluetooth_s() {
    same_as_direct(
        || {
            PhyBbExternalBinding::BluetoothTxGain(
                PhyBluetoothTxGainInitExternalBinding::TxDcPwdet {
                    parameters: TX_DC_PWDET,
                    tx_path_value: 5,
                },
            )
        },
        |completion| match completion {
            PhyBbInitCompletion::BluetoothTxGain(PhyBluetoothTxGainInitCompletion::TxDcPwdet(
                result,
            )) => Some(result),
            _ => None,
        },
        |timer, registers, record| {
            super::super::super::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
                timer,
                registers,
                TX_DC_PWDET,
                crate::tx::dc_power_detector::PhyTxDcPwdetMode::Bluetooth { tx_path_value: 5 },
                &mut crate::tx::sar::Unwatched,
                record,
            )
            .expect("the slot holds the fields")
        },
        Site::PbusBusy(WaitSite::TxDcPowerDetector),
    );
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
                    super::super::super::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
                        timer,
                        registers,
                        TX_DC_PWDET,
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
                    let _result = crate::tx::dc_power_detector::tx_dc_pwdet::<RomShortDelay, _, _>(
                        timer,
                        registers,
                        TX_DC_PWDET,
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
    let mut record = PhyRecord::Clean;
    let result = with_hardware(&log, memories, |hardware| {
        super::super::super::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
            &timer,
            hardware,
            TX_DC_PWDET,
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
            &mut crate::tx::sar::Unwatched,
            &mut record,
        )
    })
    .expect("each memory holds its block's window");
    assert_eq!(result, Err(PhyTargetPortError::HardwareInvariant));
    assert_eq!(record, PhyRecord::Clean);
    assert!(
        log.accesses()
            .iter()
            .all(|access| access.direction != oer_tools_test_journal::Direction::Write)
    );
}
