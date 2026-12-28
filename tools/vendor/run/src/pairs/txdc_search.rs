//! The pair of `phy_txdc_cal_pwdet_new`: the library's search of a row's two DC codes through the
//! power detector against ours, over a detector whose reading is a parabola of the two codes.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::{Direction, JournalLog};
use oer_portable_values_address_space::{Address, Image, Offset};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    PhyTxDcPwdetSearchRequest, TransmitDcPoints, Unwatched,
    record::{PhyRecord, WaitSite},
    tx_dc_pwdet_search,
};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::Sar;

use super::{Devices, Pair, Start, Step, Structures};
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
                .flat_map(|code| code.to_le_bytes())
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
    fill: 0,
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
    memories: RadioMemories,
) -> Result<super::Made, String> {
    let mut record = PhyRecord::CLEAN;
    with_sensed_hardware(log, memories, |hardware| {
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
    .map_err(|error| format!("{error:?}"))
    .and_then(|ended| ended)
    .map(|_| super::Made::accesses(log))
}

/// Whether `step` reads the power detector's sample (`fe+0x81c`, `POWER_DETECTOR_SAR_RESULT`).
fn samples(step: &Step) -> bool {
    matches!(step, Step::Access(access)
        if access.region.name() == "fe"
            && access.offset == Offset::new(0x81c)
            && access.direction == Direction::Read)
}

/// How ours differs from the vendor's `phy_txdc_cal_pwdet_new`: in how the least is found. The
/// vendor scans each component code by code and takes the middle of the least's band; ours fits a
/// parabola through three codes. So the steps up to the first write behind the last sample are ours's
/// own (the read before it finds the last measurement's command), and leave each word but that
/// command's as the vendor's leave it. From that write on the steps are the vendor's exactly: the
/// four codes found, forced one by one.
///
/// SOURCE: HW_S31_TX_DC_DENSE_SCAN_20261212 (the leakage left by the vendor's code and by the
/// parabola's is the same within the detector's noise) and
/// HW_S31_TX_DC_UNDER_TRAFFIC_20261212, by which the search departs. Over a parabola whose least
/// lies further than a spacing from the start the vendor's scan ends three and two codes off it,
/// and ours at it (`registration --detector far`): there the two part, within that noise.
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
    expected.extend_from_slice(found);
    expected
}
