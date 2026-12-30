//! The pair of `phy_txdc_cal_pwdet_new`: the library's search of a row's two DC codes through the
//! power detector against ours, over a detector whose reading is a parabola of the two codes.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_fe_model::power_detector::Sar;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Direction, JournalLog, offset};
use oer_portable_values_address_space::{Address, Image};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_sensed_hardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyTxDcPwdetSearchRequest, TransmitDcPoints, Unwatched,
    record::{PhyRecord, WaitSite},
    tx_dc_pwdet_search,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::{Devices, End, Pair, Start, Step, Structures, found_at};
use crate::registration::Detector;

/// What the detector reads: nothing, or a parabola whose least lies within a spacing of the
/// start.
const CASES: [Detector; 2] = [Detector::Quiet, Detector::Near];

/// The pair.
pub const PAIR: Pair<Detector> = Pair {
    name: "txdc-search",
    vendor: "phy_txdc_cal_pwdet_new",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_phy::tx_dc_pwdet_search",
    start: Start::InLibrary,
    first: None,
    arguments,
    structures: Some(Structures {
        given: |_| {
            let codes: Vec<u8> = START
                .codes()
                .iter()
                .flat_map(|code| code.get().to_le_bytes())
                .collect();
            vec![super::structure(CODES, &[(0, &codes)])]
        },
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "the least is found by a parabola's fit, and left as the vendor's scan leaves it",
    ],
    expected: super::Expected::Call(expected),
};

/// The codes the search begins from, the registration's.
const START: TransmitDcPoints = TransmitDcPoints::MIDDLE;

/// Where the vendor's codes lie.
const CODES: Address<Image> = Address::new(0xfffd_1000);

/// The vendor's arguments: the codes' place, nothing printed, Wi-Fi's mode, both components.
/// SOURCE: Blobray `function-records --function phy_txdc_cal_pwdet_init` over
/// `pin:esp32s31/libphy`, +0x14c to +0x158, its own arguments `(1, 0, 0)`.
fn arguments(_case: Detector) -> Vec<(Reg, u32)> {
    vec![
        (Reg::A0, CODES.get()),
        (Reg::A1, 0),
        (Reg::constant::<12>(), 0),
        (Reg::constant::<13>(), 1),
    ]
}

fn models(case: Detector) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        super::written(),
    );
    devices.fe.sar = Sar::new(case.script());
    devices
}

fn run_ours<'c>(
    _case: Detector,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, |hardware| {
        tx_dc_pwdet_search::<_, _>(
            counter,
            hardware,
            PhyTxDcPwdetSearchRequest {
                row: Index::FIRST,
                initial: START,
            },
            &mut Unwatched,
            &mut record,
            WaitSite::TxDcPowerDetectorSearch,
        )
        .map_err(|fault| format!("{fault:?}"))
    })
    .map(|_| super::Made::accesses(log))
}

/// Whether `step` reads the power detector's sample (`fe+0x81c`, `POWER_DETECTOR_SAR_RESULT`).
fn samples(step: &Step) -> bool {
    matches!(step, Step::Access(access)
        if access.region == oer_soc_espressif_esp32s31_testing_models::regions::fe::REGION
            && access.offset == offset!(oer_ip_espressif_fe_block::registers::power_detector_sar_result::OFFSET)
            && access.direction == Direction::Read)
}

/// The four words of the detector's result as a search leaves them: each side's own last sample, for nobody writes them and
/// the hardware does at the next conversion alone. Ours lies between the least and the greatest that the vendor's scan
/// `search` read there, the two lanes of a word taken as one number, and every other bit is the vendor's.
fn last_samples(search: &[Step]) -> Vec<Step> {
    use oer_ip_espressif_fe_block::registers::{
        power_detector_sar_result::{OFFSET, SAR_SAMPLE_LOW_MASK, SAR_SAMPLE_MASK},
        power_detector_sar_result_1, power_detector_sar_result_2, power_detector_sar_result_3,
    };
    let region = oer_soc_espressif_esp32s31_testing_models::regions::fe::REGION;
    let lanes = SAR_SAMPLE_MASK | SAR_SAMPLE_LOW_MASK;
    [
        offset!(OFFSET),
        offset!(power_detector_sar_result_1::OFFSET),
        offset!(power_detector_sar_result_2::OFFSET),
        offset!(power_detector_sar_result_3::OFFSET),
    ]
    .into_iter()
    .filter_map(|offset| {
        let found = || {
            search
                .iter()
                .filter_map(|step| found_at(step, region, offset))
        };
        Some(Step::Ends(End::Found {
            region,
            offset,
            lanes,
            least: found().map(|word| word & lanes).min()?,
            greatest: found().map(|word| word & lanes).max()?,
            rest: found().next_back()? & !lanes,
        }))
    })
    .collect()
}

/// How ours differs from the vendor's `phy_txdc_cal_pwdet_new`: in how the least is found. The
/// vendor scans each component code by code and takes the middle of the least's band; ours fits a
/// parabola through three codes. So the steps up to the first write behind the last sample are ours's
/// own (the read before it finds the last measurement's command), and leave each word but that
/// command's as the vendor's leave it, and the detector's result as its own last sample ([`last_samples`]). From that write on the steps are the vendor's exactly: the
/// four codes found, forced one by one.
///
/// SOURCE: HW_S31_TX_DC_DENSE_SCAN_20261212 (the leakage left by the vendor's code and by the
/// parabola's is the same within the detector's noise) and
/// HW_S31_TX_DC_UNDER_TRAFFIC_20261212, by which the search departs. Over a parabola whose least
/// lies further than a spacing from the start the vendor's scan ends three and two codes off it,
/// and ours at it (`registration --world far`): there the two part, within that noise.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let last_sample = vendor.iter().rposition(samples).unwrap_or(0);
    let found = vendor
        .iter()
        .enumerate()
        .skip(last_sample)
        .find(|(_, step)| matches!(step, Step::Access(access) if access.direction == Direction::Write))
        .map_or(vendor.len(), |(at, _)| at);
    let (search, found) = vendor.split_at_checked(found).unwrap_or((vendor, &[]));
    let mut expected = vec![Step::Own];
    expected.extend(super::left(search, found).into_iter().map(Step::Ends));
    expected.extend(last_samples(search));
    expected.extend_from_slice(found);
    expected
}
