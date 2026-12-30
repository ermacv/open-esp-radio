//! The pairs of the wait for the power detector's converter: the ROM's `phy_pwdet_tone_start`, one conversion,
//! against [`start_conversion`]; and the ROM's `phy_pwdet_code_cal`, whose eight wait as that one does, against [`pwdet`].

use oer_analysis_journal_run::planes::Mark;
use oer_ip_espressif_fe_block::registers::power_detector_sar_control_status;
use oer_ip_espressif_fe_model::power_detector::{SEEN_READY_BEHIND_A_TRIGGER, Sar, SarScript};
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_portable_machine_model::{JournalLog, JournalPlaces, RunDuration, offset};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::WithCalibration;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::SensedHardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyTxCalibrationParameters, TransmitDcPoints, Unwatched, pwdet,
    record::{PhyRecord, WaitSite},
    start_conversion,
};
use oer_soc_espressif_esp32s31_testing_models::regions::fe;

use super::{Devices, Pair, Start, Step, with_pace};

/// How long the converter takes from its trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Busy(Duration);

/// Ready at once, and as late as a board was first seen to have it.
const CASES: [Busy; 2] = [Busy(Duration::ZERO), Busy(SEEN_READY_BEHIND_A_TRIGGER)];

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
            start_conversion::<_, _>(counter, hardware, &mut Unwatched, record, site)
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
        "the wait of each conversion has an end, and a microsecond is held between its samples",
    ],
    ..PAIR
};

fn models(Busy(length): Busy) -> Devices {
    let mut devices = super::as_written(());
    devices.fe.sar = Sar::new(SarScript {
        ready: Readiness::After(length),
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

/// How ours differs from the vendor's `phy_pwdet_tone_start`, and `phy_pwdet_code_cal` whose conversions are that
/// function's, computed from the vendor's steps: the vendor's, but **the wait has an end, and a
/// microsecond is held between its samples** (`READY_POLL`, 40 samples).
///
/// The vendor reads the ready bit again at once, for ever; a converter that never ends would hold the PHY's task
/// with it. The end is counted in samples, and the hold gives the count a length, 39 µs, twice the longest
/// conversion measured. The end is not seen here, for a device that is never ready gives the vendor's run
/// none.
///
/// SOURCE: rev0 ROM `phy_pwdet_tone_start`; `CLAUDE.md`, "Execution" (a poll has a named count and period).
fn expected(vendor: &[Step]) -> Vec<Step> {
    with_pace(
        vendor,
        fe::REGION,
        offset!(power_detector_sar_control_status::OFFSET),
        RunDuration::from_micros(1),
    )
}
