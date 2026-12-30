//! The pair of `TRC_PER_IS_GOOD`: whether a share is good enough for a faster record, by
//! the vendor and by ours, `is_good`. The controller is laid as in
//! [`super::rate_evaluated`].

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::JournalLog;
use oer_protocols_ieee80211_wire::power::Snr;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_control::{SuccessShare, is_good};
use oer_soc_espressif_family_radio_ieee80211_policy::rate_record::RecordIndex;
use oer_soc_espressif_family_radio_ieee80211_policy::rate_schedule::schedule_state;

use super::rate_evaluated::{self, CONTROLLER, record};
use super::{Answers, Devices, Made, Pair, Start, Step, Structures};

/// A record of an HE link, a share in 128 parts and the ACKs' SNR.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    index: RecordIndex,
    share: SuccessShare,
    snr: Snr,
}

const fn case<const INDEX: usize>(share: u8, snr: i8) -> Case {
    Case {
        index: RecordIndex::constant::<INDEX>(),
        share: SuccessShare::of_parts(share),
        snr: Snr::new(snr),
    }
}

/// On both sides of each edge: of a hundred, of the threshold and two, of a margin; and
/// below zero, where the vendor gives a margin and ours none.
const CASES: [Case; 16] = [
    // Record 5 is worth its place at 96, for 26 dB.
    case::<5>(100, 20),
    case::<5>(101, 20),
    case::<5>(86, 36),
    case::<5>(85, 36),
    case::<5>(68, 60),
    case::<5>(69, 60),
    // Record 1 at 114, for 41 dB; record 10 at 50, for 8; record 13 is 1 Mb/s, at 30.
    case::<1>(116, 0),
    case::<1>(117, 0),
    case::<10>(100, 8),
    case::<10>(101, 8),
    case::<13>(101, 0),
    case::<5>(69, -1),
    case::<5>(100, -1),
    case::<5>(101, -1),
    case::<1>(100, -30),
    case::<1>(117, i8::MIN),
];

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "rate-good",
    vendor: "TRC_PER_IS_GOOD",
    ours: "oer_soc_espressif_family_radio_ieee80211_policy::rate_control::is_good",
    start: Start::MacInstalled,
    first: None,
    arguments: |case| {
        vec![
            (Reg::A0, CONTROLLER.get()),
            (Reg::A1, u32::from(case.share.parts())),
        ]
    },
    structures: Some(Structures {
        given: |case| rate_evaluated::given(rate_evaluated::Case::at(case.index, case.snr)),
        left: |_| Vec::new(),
    }),
    pointers: &super::mac_start::OPERATING_SYSTEM,
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: Answers::Compared,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["an SNR below zero gives nothing of the share back"],
    expected: super::Expected::Case(expected),
};

fn run_ours<'c>(
    case: Case,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let record = record(case.index).ok_or("the link has the record")?;
    let good = is_good(schedule_state(record), case.share, Some(case.snr));
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: vec![Step::Answer(u32::from(good))],
    })
}

/// How ours differs, computed from the vendor's answer: the vendor's, but **an SNR below
/// zero gives nothing of the share back**. The vendor stores a signed octet
/// (`rcUpdateTxDone+0x4a..+0x4c`) and loads it here without its sign (`+0xa`, `lbu`), so
/// that -1 dB is 255, far above every rate's need; the owner's word, 2026-12-26. Such a
/// share is good in ours past the edges alone, whatever the vendor answered.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let threshold = record(case.index).map_or(0, |record| {
        schedule_state(record).threshold.parts().saturating_add(2)
    });
    let short = case.share.parts() <= threshold.max(100);
    vendor
        .iter()
        .map(|step| match step {
            Step::Answer(_) if case.snr.db() < 0 && short => Step::Answer(0),
            step => *step,
        })
        .collect()
}
