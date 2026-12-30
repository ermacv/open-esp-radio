//! The pair of `rcGet11AXHighestRateIdx`: the first record of an HE link by the highest
//! rate that the peer receives, by the vendor and by ours, the record that a link of
//! `StaRateControlAssociation` begins at.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::JournalLog;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::LinkMetric;
use oer_protocols_ieee80211_wire::phy::HeMcs;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::{
    HeLowMetricReportFeatures, LongRangeRates, Peering, StaRateControlAssociation,
    StaRateControlAssociationInput, StaRateControlPeerHighestRate, StaRateControlPhy,
};

use super::{Answers, Devices, Made, Pair, Start, Step};

/// An HE-MCS that is a peer's highest, and its rate at 20 MHz, one stream and 0.8 us, in
/// halves of a megabit, as the vendor is asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    mcs: HeMcs,
    half_megabits: u32,
}

/// Every rate that the vendor's table has, by the MCS.
const CASES: [Case; 10] = {
    const LOWEST: HeMcs = match HeMcs::new(0) {
        Some(mcs) => mcs,
        None => panic!("the table begins with an HE-MCS"),
    };
    let mut cases = [Case {
        mcs: LOWEST,
        half_megabits: 0,
    }; 10];
    let mut half_megabits: &[u32] = &[17, 34, 51, 68, 104, 137, 154, 172, 206, 229];
    let mut at = 0_u8;
    let mut rest: &mut [Case] = &mut cases;
    while let (Some((next, left)), [rate, rates @ ..]) = (rest.split_first_mut(), half_megabits) {
        *next = Case {
            mcs: match HeMcs::new(at) {
                Some(mcs) => mcs,
                None => panic!("ten of the twelve"),
            },
            half_megabits: *rate,
        };
        at = at.saturating_add(1);
        (rest, half_megabits) = (left, rates);
    }
    cases
};

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "rate-highest",
    vendor: "rcGet11AXHighestRateIdx",
    ours: "oer_soc_espressif_family_radio_ieee80211_policy::rate_control::StaRateControlAssociation::new",
    start: Start::Mac,
    first: None,
    arguments: |case| vec![(Reg::A0, case.half_megabits)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: Answers::Compared,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["a peer of HE-MCS 0 to 7 begins at the record of HE-MCS 7"],
    expected: super::Expected::Case(expected),
};

fn run_ours<'c>(
    case: Case,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let link = StaRateControlAssociation::new(StaRateControlAssociationInput {
        phy: StaRateControlPhy::He,
        link_metric: LinkMetric::new(Dbm::new(0), Dbm::new(0)),
        p2p: Peering::Infrastructure,
        peer_highest_rate: Some(StaRateControlPeerHighestRate::he20_one_spatial_stream(
            case.mcs,
        )),
        long_range_rates: LongRangeRates::Absent,
        he_low_metric_report: HeLowMetricReportFeatures::default(),
    });
    let record = u32::try_from(link.current_schedule().index().get())
        .map_err(|_| "a record's place is below sixteen")?;
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: vec![Step::Answer(record)],
    })
}

/// How ours differs, computed from the vendor's answer: the vendor's, but **a peer of
/// HE-MCS 0 to 7 begins at the next record**. The vendor's, record 2, is HE-MCS 8, which
/// such a peer does not receive (IEEE Std 802.11-2024, 26.15.4.1); the owner's word,
/// 2026-12-26.
/// SOURCE(esp32s31): `libpp[trc.o]::rcGet11AXHighestRateIdx+0x7c..+0x82`.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .map(|step| match step {
            Step::Answer(record) if case.mcs.index() == 7 => Step::Answer(record.saturating_add(1)),
            step => *step,
        })
        .collect()
}
