//! The power detector's reference codes over the models, against the
//! vendor's order written out on a journal of its own; the outcomes and
//! the records against the vendor's arithmetic.

use super::*;
use crate::record::ExhaustedWait;
use crate::tx::power_detector::{PhyPwdetOutcome, PhyPwdetParameters};
use crate::tx::sar::ReadyPoll;

fn parameters(already_calibrated: bool, clear: bool) -> PhyPwdetParameters {
    PhyPwdetParameters {
        already_calibrated,
        pbus_tx_path_value: ENVIRONMENT.pbus_tx_path_value,
        pbus_rx_path_value: ENVIRONMENT.pbus_rx_path_value,
        dco: ENVIRONMENT.dco,
        clear_tone_after_ready: clear,
        reference_codes: REFERENCE_CODES,
    }
}

/// The vendor's `phy_pwdet_code_cal`: PBUS's debug mode with the entry's
/// force tests, one that runs out ending it with the work mode alone;
/// then the calibration path, the reference codes by reference
/// conversions, and the environment's exit whole.
///
/// SOURCE: rev0 ROM `phy_pwdet_code_cal`, `phy_pwdet_ref_code`.
fn vendor_pwdet<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    clear: bool,
) {
    if vendor_entry(counter, hardware, ENVIRONMENT) {
        let _ended = vendor_reference_codes(counter, hardware, ReadyPoll::Reference, clear);
        vendor_exit(counter, hardware, ENVIRONMENT);
    } else {
        work_mode(counter, hardware);
    }
}

/// The codes over `make` against the vendor's: their result and their
/// record.
fn run(
    make: impl Fn() -> Devices,
    already: bool,
    clear: bool,
) -> (Result<PhyPwdetOutcome, PhyFault>, PhyRecord) {
    same(
        make,
        |counter, hardware, record| {
            crate::tx::power_detector::pwdet::<RomShortDelay, _>(
                counter,
                hardware,
                parameters(already, clear),
                record,
                WaitSite::TxPowerDetector,
            )
        },
        |counter, hardware| {
            if !already {
                vendor_pwdet(counter, hardware, clear);
            }
        },
    )
}

/// `phy_pwdet_code_cal`: PBUS's debug mode with the entry's force tests,
/// the calibration path, the reference tone at 0x50; the controls 0 and
/// 0x5555, each before four reference conversions whose average is its
/// code, then 0xaaaa; the tone stopped, the path down, the exit's force
/// tests and the work mode.
#[test]
fn the_codes_are_measured_between_their_controls_in_the_environment() {
    const SAMPLES: Samples =
        Samples::Listed(&[0x120, 0x121, 0x122, 0x125, 0x160, 0x161, 0x162, 0x165]);
    for clear in [false, true] {
        for ready in [0, 1] {
            assert_eq!(
                run(
                    || sampled(Conversion::After(ready), SAMPLES, IDLE),
                    false,
                    clear
                ),
                (
                    Ok(PhyPwdetOutcome {
                        reference_codes: [0x122, 0x162],
                        calibrated: true,
                        measurement_performed: true,
                    }),
                    PhyRecord::Clean
                ),
                "{clear} {ready}"
            );
        }
    }
}

#[test]
fn calibrated_already_makes_no_access() {
    let (result, _) = run(|| devices(Conversion::After(0), IDLE), true, true);
    assert_eq!(
        result,
        Ok(PhyPwdetOutcome {
            reference_codes: REFERENCE_CODES,
            calibrated: true,
            measurement_performed: false,
        })
    );
}

/// A force test of the entry that runs out takes down the work mode
/// alone: no force test after it, the path never turned on nor off, PBUS
/// back in its work mode; the record keeps the command that ran out, at
/// the site.
#[test]
fn an_entry_that_runs_out_takes_down_the_work_mode_alone() {
    for (stuck, &(selector, path, value)) in debug_forces(ENVIRONMENT).iter().enumerate() {
        let (result, record) = run(
            || devices(Conversion::After(0), PbusScript::StuckFrom(stuck)),
            false,
            true,
        );
        assert_eq!(result, Err(PhyFault::Pbus), "{stuck}");
        assert_eq!(record.count(), 1, "{stuck}");
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::TxPowerDetector,
                transaction: Transaction::Pbus(crate::analog::pbus::ForceTest::new(
                    crate::analog::pbus::PbusPoint::new(selector, path),
                    value
                )),
            }),
            "{stuck}"
        );
    }
}

/// A conversion that never reads ready ends the codes there: the tone
/// stopped, the path down, then the work mode, all of it.
#[test]
fn a_conversion_that_never_reads_ready_takes_everything_down() {
    let (result, record) = run(|| devices(Conversion::Never, IDLE), false, true);
    assert_eq!(result, Err(PhyFault::SarReady));
    assert_eq!(record.count(), 1);
}
