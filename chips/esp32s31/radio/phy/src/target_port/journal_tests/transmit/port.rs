//! Each transmit action a parent hands the port, run through it: the
//! procedure the action names, in the action's mode and at the action's
//! site, against the procedure called directly with that mode and site,
//! over the same answers, ready and never ready. And the TX DC through the
//! power detector's wrapper: the restore slot's two fields prepared before
//! the procedure and restored after it.

use oer_chips_esp32s31_hal::radio::phy::registers::journal::PbusAnswers;
use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    power_detector_calibrations, power_detector_table_lows,
};
use oer_portable_mmio::journal::Access;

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

/// `run` over the chip's blocks answering `answers`, TSENS acquired: its
/// result, its record and its accesses after the acquisition.
fn journal<A: Answers, R>(
    answers: A,
    run: impl FnOnce(&super::super::Stepping, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> R,
) -> (R, PhyRecord, std::vec::Vec<Access>) {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let timer = super::super::Stepping::default();
    let mut record = PhyRecord::Clean;
    let log = &log;
    let (result, start) = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        let start = log.accesses().len();
        (run(&timer, hardware, &mut record), start)
    })
    .expect("each memory holds its block's window");
    let mut accesses = log.accesses();
    accesses.drain(..start);
    (result, record, accesses)
}

/// `binding` through the port's baseband completion.
fn through_port<A: Answers>(
    answers: A,
    binding: PhyBbExternalBinding,
) -> (
    Result<PhyBbInitCompletion, PhyTargetPortError>,
    PhyRecord,
    std::vec::Vec<Access>,
) {
    journal(answers, |timer, registers, record| {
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

/// The port's run of `binding` against `direct`'s, ready, never ready and
/// with PBUS busy from its first command: the same accesses, the same
/// record and the same completion; over the answers `site` names, the
/// record's fault at its site.
fn same_as_direct<C: core::fmt::Debug + PartialEq>(
    binding: impl Fn() -> PhyBbExternalBinding,
    completion: impl Fn(PhyBbInitCompletion) -> Option<C>,
    direct: impl Fn(&super::super::Stepping, &mut Hardware<'_, '_, Ready>, &mut PhyRecord) -> C,
    site: Site,
) {
    for (ready, pbus) in [
        (ReadyAfter::After(0), IDLE),
        (ReadyAfter::Never, IDLE),
        (ReadyAfter::After(0), PbusAnswers::StuckFrom(0)),
    ] {
        let (ported, port_record, port_accesses) = through_port(answers(ready, pbus), binding());
        let (directly, direct_record, direct_accesses) = journal(answers(ready, pbus), &direct);
        let ported = ported.map(&completion);
        assert_eq!(ported, Ok(Some(directly)), "{ready:?} {pbus:?}");
        assert_eq!(port_record, direct_record, "{ready:?} {pbus:?}");
        assert!(port_accesses == direct_accesses, "{ready:?} {pbus:?}");
        let at = match (site, ready, pbus) {
            (Site::NeverReady(at), ReadyAfter::Never, _) => Some(at),
            (Site::PbusBusy(at), _, PbusAnswers::StuckFrom(_)) => Some(at),
            _ => None,
        };
        if let Some(at) = at {
            assert_eq!(port_record.last().map(|wait| wait.site), Some(at));
        }
    }
}

type Ready = SarAnswers<TxDcAnswers<Rest>>;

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

/// The wrapper over `answers`: its answer, its record and its accesses.
fn wrapped<A: Answers>(
    answers: A,
) -> (
    Result<Result<crate::tx::dc_power_detector::PhyTxDcPwdetOutcome, PhyFault>, PhyTargetPortError>,
    PhyRecord,
    std::vec::Vec<Access>,
) {
    journal(answers, |timer, registers, record| {
        super::super::super::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
            timer,
            registers,
            TX_DC_PWDET,
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
            &mut crate::tx::sar::Unwatched,
            record,
        )
    })
}

/// `phy_txdc_cal_pwdet_init`'s two fields: before the procedure's first
/// access the table's low byte is 0xf0 and the control's calibration
/// field 0x78, which every write of the control keeps until the end; then
/// both return to the values read before (here 0), ready or not.
#[test]
fn the_wrapper_prepares_the_slot_s_fields_and_restores_them() {
    for ready in [ReadyAfter::After(0), ReadyAfter::Never] {
        let (result, record, accesses) = wrapped(answers(ready, IDLE));
        match ready {
            ReadyAfter::Never => {
                assert_eq!(result, Ok(Err(PhyFault::SarReady)));
                assert_eq!(
                    record.last().map(|wait| wait.site),
                    Some(WaitSite::TxDcPowerDetectorSearch)
                );
            }
            ReadyAfter::After(_) => assert!(matches!(result, Ok(Ok(_))), "{result:?}"),
        }
        assert_eq!(power_detector_table_lows(&accesses), [0xf0, 0], "{ready:?}");
        let calibrations = power_detector_calibrations(&accesses);
        let (last, before) = calibrations.split_last().expect("the control written");
        assert_eq!(*last, 0, "{ready:?}");
        assert!(before.len() > 1, "{ready:?}");
        assert!(before.iter().all(|&field| field == 0x78), "{ready:?}");
        // The two fields first: the run's first two writes are theirs.
        let writes: std::vec::Vec<Access> = accesses
            .iter()
            .filter(|access| access.direction == oer_portable_mmio::journal::Direction::Write)
            .take(2)
            .cloned()
            .collect();
        assert_eq!(power_detector_table_lows(&writes), [0xf0], "{ready:?}");
        assert_eq!(power_detector_calibrations(&writes), [0x78], "{ready:?}");
    }
}

/// The slot refuses a preparation without the temperature sensor held:
/// the wrapper answers the slot's refusal, before any write.
#[test]
fn the_slot_s_refusal_is_the_wrapper_s_answer_before_any_write() {
    let mut log = JournalLog::new(answers(ReadyAfter::After(0), IDLE));
    let memories = RadioMemories::new(&mut log, 0);
    let timer = super::super::Stepping::default();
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
            .all(|access| access.direction != oer_portable_mmio::journal::Direction::Write)
    );
}
