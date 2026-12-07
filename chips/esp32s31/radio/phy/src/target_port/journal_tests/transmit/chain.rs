//! The TX chain as one program on one journal: from the TX DC to the TX
//! IQ, its accesses, record, places and answer against the chain's
//! procedures called one after another, each at its site, with what each
//! wrote handed to the next by hand.
//!
//! What it establishes: the order between the procedures (none skipped,
//! none moved, the first fault ending the chain at its step) and what the
//! program hands from one to the next (the environment from the TX DC's
//! first row, revised before TX IQ; the capacitance and its attenuation;
//! the reference codes; TX power's final attenuation; channel 6's
//! D-codes).
//!
//! What it does not establish: equality with the vendor on the chain's
//! own values. Each procedure's order is compared with the vendor's in its
//! own module, on that module's models; the chain's values against the
//! vendor's are the stand session's.

use oer_tools_test_journal::compare_runs;

use super::*;
use crate::{
    calibration::baseband::{PhyBbInitFailure as Failure, PhyBbTemperaturePass},
    tx::{
        calibration::{PhyTxCalibrationParameters, PhyTxCapParameters},
        chain::{TxChainDone, TxResults},
    },
};

/// `run` over the chip's blocks of `log`, TSENS acquired: its result and
/// its record.
fn on<A: Answers, R>(
    log: &mut JournalLog<A>,
    run: impl FnOnce(
        &crate::target_port::journal_tests::Stepping<'_>,
        &mut Hardware<'_, '_, A>,
        &mut PhyRecord,
    ) -> R,
) -> (R, PhyRecord) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = crate::target_port::journal_tests::Stepping(log.time());
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        oer_chips_esp32s31_hal::radio::phy::temperature::acquire(hardware, || {})
            .expect("TSENS is idle");
        run(&timer, hardware, &mut record)
    })
    .expect("each memory holds its block's window");
    (result, record)
}

/// The chain's procedures one after another, each writing its place in
/// `results`, what each found handed to the next by hand; the first fault
/// ends the run with the step it names.
fn one_by_one<A: Answers>(
    timer: &crate::target_port::journal_tests::Stepping<'_>,
    hardware: &mut Hardware<'_, '_, A>,
    results: &mut TxResults,
    record: &mut PhyRecord,
) -> Result<(), Failure> {
    crate::tx::dc_offset::tx_dc::<RomShortDelay, _>(
        timer,
        hardware,
        crate::tx::dc_offset::PhyTxDcMode::Wifi,
        &mut results.dc,
        record,
        WaitSite::TxDcOffset,
    )
    .map_err(Failure::TxDc)?;
    let environment = PhyTxCalibrationParameters {
        dco: results.dc.first_row(),
    };
    let reference_codes = crate::tx::power_detector::pwdet::<RomShortDelay, _>(
        timer,
        hardware,
        environment,
        record,
        WaitSite::TxPowerDetector,
    )
    .map_err(Failure::Pwdet)?;
    let capacitance = crate::tx::calibration::tx_cap::<RomShortDelay, _>(
        timer,
        hardware,
        &PhyTxCapParameters {
            environment,
            reference_codes,
        },
        record,
        WaitSite::TxCap,
    )
    .map_err(Failure::TxCap)?;
    results.capacitance = capacitance;
    crate::analog::temperature::temperature(
        timer,
        hardware,
        record,
        WaitSite::BasebandTemperatureFirst,
    )
    .map_err(|fault| Failure::Temperature {
        pass: PhyBbTemperaturePass::First,
        fault,
    })?;
    crate::tx::power::tx_power::<RomShortDelay, _>(
        timer,
        hardware,
        &crate::tx::power::PhyTxPowerParameters {
            environment,
            capacitance: capacitance.capacitance,
            initial_attenuation: capacitance.attenuation,
            reference_codes,
        },
        crate::tx::power::PhyTxPowerMode::Wifi,
        &mut results.power,
        record,
        WaitSite::TxPower,
    )
    .map_err(Failure::TxPower)?;
    crate::target_port::calibration::tx_dc_pwdet::<RomShortDelay, _, _>(
        timer,
        hardware,
        &mut results.dc,
        crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
        &mut crate::tx::sar::Unwatched,
        record,
    )
    .expect("the restore slot is free")
    .map_err(Failure::TxDcPwdet)?;
    let dcode = crate::analog::dcode::dcode::<RomShortDelay, _>(
        timer,
        hardware,
        record,
        WaitSite::BasebandDcode,
    )
    .map_err(Failure::Dcode)?;
    results.dcode = dcode;
    let [_, _, low, high, ..] = dcode.codes;
    crate::tx::iq::tx_iq_init::<RomShortDelay, _, _>(
        timer,
        hardware,
        &crate::tx::iq::PhyTxIqInitParameters {
            environment: PhyTxCalibrationParameters {
                dco: results.dc.first_row(),
            },
            capacitance: capacitance.capacitance,
            channel_6_dcode: [low, high],
            initial_attenuation: results.power.final_attenuation as i8,
            reference_codes: results.power.reference_codes,
        },
        &mut results.iq,
        record,
    )
    .map_err(Failure::TxIq)?;
    Ok(())
}

/// The program against its procedures one by one over the models `make`
/// gives: the same journal, record, places and answer. The program's
/// answer and places.
fn chain_over<M: Answers>(make: impl Fn() -> M) -> (Result<TxChainDone, Failure>, TxResults) {
    let mut chained = None;
    let mut direct = None;
    let difference = compare_runs(
        &make,
        |log| {
            chained = Some(on(log, |timer, hardware, record| {
                let mut results = TxResults::UNMEASURED;
                let answer = crate::target_port::calibration::tx_chain::<RomShortDelay, _>(
                    timer,
                    hardware,
                    &mut results,
                    record,
                )
                .expect("the restore slot is free");
                (answer, results)
            }))
        },
        |log| {
            direct = Some(on(log, |timer, hardware, record| {
                let mut results = TxResults::UNMEASURED;
                let answer = one_by_one(timer, hardware, &mut results, record);
                (answer, results)
            }))
        },
    );
    assert_eq!(difference, None);
    let ((chained, chained_results), chained_record) = chained.expect("the chain ran");
    let ((direct, direct_results), direct_record) = direct.expect("the procedures ran");
    assert_eq!(chained.map(|_| ()), direct);
    assert_eq!(chained_results, direct_results);
    assert_eq!(chained_record, direct_record);
    (chained, chained_results)
}

/// The D-code bytes: the low and the high codes differ, so that their
/// order is seen; every other analog register as written.
fn dcode_byte(address: crate::analog::i2c::Address, _: u32) -> Option<u8> {
    use crate::analog::i2c::analog_i2c::rfpll::{internal_dcode_0, internal_dcode_1};
    match address {
        address if address == internal_dcode_0::ADDRESS => Some(0b1110_1011),
        address if address == internal_dcode_1::ADDRESS => Some(0b0101_0110),
        _ => None,
    }
}

/// The analog registers of [`dcode_byte`].
type DcodeBytes = crate::analog::rfpll::journal_tests::CountedSpace<
    fn(crate::analog::i2c::Address, u32) -> Option<u8>,
>;

/// The transmit path's models over analog registers whose D-codes differ.
fn with_dcodes() -> PhyDevices<AsWritten, DcodeBytes> {
    let mut models = PhyDevices::with_analog(
        IDLE,
        WifiBaseband::Enabled,
        oer_chips_esp32s31_hal::radio::phy::devices::AnalogMaster::new(
            crate::analog::rfpll::journal_tests::AT_ONCE,
            crate::analog::rfpll::journal_tests::CountedSpace::new(
                dcode_byte as fn(crate::analog::i2c::Address, u32) -> Option<u8>,
            ),
        ),
        AsWritten,
    );
    models.fe = devices(Conversion::After(0), IDLE).fe;
    models
}

/// Models on which every procedure ends: the chain runs to its end and
/// gives its proof.
#[test]
fn the_chain_is_its_procedures_in_order_to_its_end() {
    let (answer, results) = chain_over(with_dcodes);
    let [_, _, low, high, ..] = results.dcode.codes;
    assert_ne!(low, high, "the models' D-codes differ");
    assert_eq!(answer, Ok(TxChainDone::for_tests()));
    // The run measured: its places are not their initial data.
    assert_ne!(results.dc, TxResults::UNMEASURED.dc);
    assert_ne!(results.iq, TxResults::UNMEASURED.iq);
}

/// A conversion never ready ends the chain at its first procedure, the TX
/// DC, with nothing after it run.
#[test]
fn a_conversion_never_ready_ends_the_chain_at_the_tx_dc() {
    assert!(matches!(
        chain_over(|| devices(Conversion::Never, IDLE)).0,
        Err(Failure::TxDc(_))
    ));
}

/// PBUS busy from its first command ends the chain at the TX DC's
/// environment.
#[test]
fn pbus_busy_ends_the_chain_at_the_tx_dc() {
    assert!(matches!(
        chain_over(|| devices(Conversion::After(0), PbusScript::StuckFrom(0))).0,
        Err(Failure::TxDc(PhyFault::Pbus))
    ));
}

/// A frequency never ready ends the chain in its third procedure, the TX
/// capacitance: the TX DC's place is written, every later place keeps its
/// initial data.
#[test]
fn a_frequency_never_ready_ends_the_chain_at_the_capacitance() {
    let (answer, results) = chain_over(|| {
        let mut models = devices(Conversion::After(0), IDLE);
        models.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::Never);
        models
    });
    assert_eq!(answer, Err(Failure::TxCap(PhyFault::FrequencyReady)));
    assert_ne!(results.dc, TxResults::UNMEASURED.dc);
    assert_eq!(
        TxResults {
            dc: TxResults::UNMEASURED.dc,
            ..results
        },
        TxResults::UNMEASURED
    );
}
