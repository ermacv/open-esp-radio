//! The pairs of the wait for the power detector's converter: the ROM's `phy_pwdet_tone_start`, one conversion,
//! against [`start_conversion`]; and the ROM's `phy_pwdet_code_cal`, whose eight ours waits for otherwise, against [`pwdet`].

use oer_analysis_journal_run::planes::Mark;
use oer_ip_espressif_fe_block::registers::power_detector_sar_control_status;
use oer_ip_espressif_fe_model::power_detector::{Conversion, Sar, SarScript};
use oer_portable_machine_model::{JournalLog, JournalPlaces, RunDuration, offset};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyTxCalibrationParameters, ReadyPoll, TransmitDcPoints, Unwatched, pwdet,
    record::{PhyRecord, WaitSite},
    start_conversion,
};
use oer_soc_espressif_esp32s31_hal::radio::{clocks::WithCalibration, owner::SensedHardware};
use oer_soc_espressif_esp32s31_testing_models::regions::fe;
use oer_soc_espressif_esp32s31_testing_radio::with_sensed_hardware;

use super::{Devices, Pair, Start, Step, with_pace};

/// The reads that find the converter busy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Busy(u32);

const CASES: [Busy; 2] = [Busy(0), Busy(3)];

/// The pair of one conversion.
pub const PAIR: Pair<Busy> = Pair {
    name: "tone-sar",
    vendor: "phy_pwdet_tone_start",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::start_conversion",
    start: Start::RomInLibrary,
    first: None,
    arguments: |_| Vec::new(),
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours: |_, counter, log| {
        made(log, |hardware, record, site| {
            start_conversion::<_, _>(
                counter,
                hardware,
                ReadyPoll::Tone,
                &mut Unwatched,
                record,
                site,
            )
        })
    },
    answered: &[],
    differences: &["the wait has an end, and a microsecond is held between its samples"],
    expected: super::Expected::Call(expected),
};

/// The pair of the reference codes, which the baseband's first pass measures.
pub const REFERENCE: Pair<Busy> = Pair {
    name: "pwdet-code-cal",
    vendor: "phy_pwdet_code_cal",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::pwdet",
    start: Start::RomInLibrary,
    arguments: |_| Vec::new(),
    run_ours: |_, counter, log| {
        made(log, |hardware, record, site| {
            let environment = PhyTxCalibrationParameters {
                dco: TransmitDcPoints::UNMEASURED,
            };
            pwdet::<_>(counter, hardware, environment, record, site).map(|_| ())
        })
    },
    differences: &[
        "the wait of each conversion has an end in time, and holds nothing between its samples",
    ],
    expected: super::Expected::Call(expected_of_reference),
    ..PAIR
};

fn models(Busy(reads): Busy) -> Devices {
    let mut devices = super::as_written(());
    devices.fe.sar = Sar::new(SarScript {
        ready: Conversion::After(reads),
        ..SarScript::QUIET
    });
    devices
}

/// `made` by ours on `log`.
fn made<'c>(
    log: &'c JournalLog<Devices, Mark>,
    run: impl FnOnce(
        &mut SensedHardware<'_, JournalPlaces<'c, Devices, Mark>, WithCalibration>,
        &mut PhyRecord,
        WaitSite,
    ) -> Result<(), oer_soc_espressif_esp32s31_drivers_radio_phy::fault::PhyFault>,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        run(hardware, &mut record, WaitSite::TxPowerDetector)
    })
    .map_err(|fault| format!("{fault:?}, the record's last wait {:?}", record.last()))
    .map(|()| super::Made::accesses(log))
}

/// `vendor` with `pace` between the samples of the converter's ready bit.
fn paced(vendor: &[Step], pace: Option<RunDuration>) -> Vec<Step> {
    with_pace(
        vendor,
        fe::REGION,
        offset!(power_detector_sar_control_status::OFFSET),
        pace,
    )
}

/// How ours differs from the vendor's `phy_pwdet_tone_start`, computed from the vendor's steps: the vendor's,
/// but **the wait has an end, and a microsecond is held between its samples** (`READY_POLL`, 40 samples).
///
/// The vendor reads the ready bit again at once, for ever; a converter that never ends would hold the PHY's task
/// with it. The end is counted in samples, and the hold gives the count a length, 39 µs, twice the longest
/// conversion measured. The end is not seen here, for a device that is never ready gives the vendor's run
/// none.
///
/// SOURCE: rev0 ROM `phy_pwdet_tone_start`; `CLAUDE.md`, "Execution" (a poll has a named count and period).
fn expected(vendor: &[Step]) -> Vec<Step> {
    paced(vendor, Some(RunDuration::from_micros(1)))
}

/// How ours differs from the vendor's `phy_pwdet_code_cal`, computed from the vendor's steps: the vendor's, but
/// **the wait of each conversion has an end in time**, the observation settle's 20 µs, and reads again at once as
/// the vendor's does (`ReadyPoll::Reference`). So what [`expected`] says of a conversion elsewhere is not so in
/// this function's.
///
/// SOURCE: as [`expected`].
fn expected_of_reference(vendor: &[Step]) -> Vec<Step> {
    paced(vendor, None)
}
