//! The power detector's reference codes over the models, against the
//! vendor's order written out on a journal of its own; the outcomes and
//! the records against the vendor's arithmetic.

use super::*;
use crate::record::ExhaustedWait;

/// The vendor's `phy_pwdet_code_cal`: PBUS's debug mode with the entry's
/// force tests, one that runs out ending it with the work mode alone;
/// then the calibration path, the reference codes, and the environment's exit whole.
///
/// SOURCE: rev0 ROM `phy_pwdet_code_cal`, `phy_pwdet_ref_code`.
fn vendor_pwdet<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    clear: crate::tx::sar::ToneArm,
) {
    if vendor_entry(counter, hardware, ENVIRONMENT) {
        let _ended = vendor_reference_codes(counter, hardware, clear);
        vendor_exit(counter, hardware);
    } else {
        work_mode(counter, hardware);
    }
}

/// The codes over `make` against the vendor's: their result and their
/// record.
fn run(make: impl Fn() -> Devices) -> (Result<crate::ReferenceCodes, PhyFault>, PhyRecord) {
    same(
        make,
        |counter, hardware, record| {
            crate::tx::power_detector::pwdet::<_>(
                counter,
                hardware,
                ENVIRONMENT,
                record,
                WaitSite::TxPowerDetector,
            )
        },
        |counter, hardware| vendor_pwdet(counter, hardware, crate::tx::sar::ToneArm::Kept),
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
    for ready in [
        Readiness::AtFirstRead,
        Readiness::After(oer_ip_espressif_fe_model::power_detector::SEEN_READY_BEHIND_A_TRIGGER),
    ] {
        assert_eq!(
            run(|| sampled(ready, SAMPLES, IDLE)),
            (
                Ok(crate::ReferenceCodes::halfwords([0x122, 0x162])),
                PhyRecord::CLEAN
            ),
            "{ready:?}"
        );
    }
}

/// A force test of the entry that runs out takes down the work mode
/// alone: no force test after it, the path never turned on nor off, PBUS
/// back in its work mode; the record keeps the command that ran out, at
/// the site.
#[test]
fn an_entry_that_runs_out_takes_down_the_work_mode_alone() {
    for (stuck, &(selector, path, value)) in debug_forces(ENVIRONMENT).iter().enumerate() {
        let (result, record) =
            run(|| devices(Readiness::AtFirstRead, PbusScript::StuckFrom(stuck)));
        assert_eq!(result, Err(PhyFault), "{stuck}");
        assert_eq!(record.count(), 1, "{stuck}");
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site: WaitSite::TxPowerDetector,
                transaction: Transaction::Pbus(oer_ip_espressif_fe_block::pbus::ForceTest::new(
                    oer_ip_espressif_fe_block::pbus::PbusPoint::new(selector, path),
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
    let (result, record) = run(|| devices(Readiness::Never, IDLE));
    assert_eq!(result, Err(PhyFault));
    assert_eq!(record.count(), 1);
    assert_eq!(
        record.last_cause(),
        Some((WaitSite::TxPowerDetector, crate::record::Cause::SarReady))
    );
}
