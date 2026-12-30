//! The pair of `hal_he_set_co_hosted_bss`, the set of BSSIDs that an HE network announces, against ours
//! (`Mac::set_co_hosted_bss`). The other calls of an association's installation are the vendor's
//! exactly and have no pair (`BLOB_LIBPP_HE_ASSOCIATION_RUN_20261228`).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::multi_bssid_control::MULTI_BSSID_ENABLE_MASK;
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_portable_machine_model::{Direction, JournalLog};
use oer_portable_values_bounded::Index;

use super::{Devices, Made, Pair, Start, Step, Structures};

/// The Max Co-Hosted BSSID Indicator of a network that announces one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hosted(Option<u8>);

const CASES: [Hosted; 10] = [
    Hosted(None),
    Hosted(Some(0)),
    Hosted(Some(1)),
    Hosted(Some(2)),
    Hosted(Some(3)),
    Hosted(Some(4)),
    Hosted(Some(5)),
    Hosted(Some(6)),
    Hosted(Some(7)),
    Hosted(Some(8)),
];

/// The pair.
pub const PAIR: Pair<Hosted> = Pair {
    name: "he-co-hosted",
    vendor: "hal_he_set_co_hosted_bss",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::set_co_hosted_bss",
    start: Start::Mac,
    first: None,
    arguments: |Hosted(indicator)| {
        vec![
            (Reg::A0, indicator.is_some().into()),
            (Reg::A1, indicator.unwrap_or(0).into()),
        ]
    },
    // The vendor's log, which returns.
    structures: Some(Structures {
        given: |_| super::mac_start::operating_system(),
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::Its {
        fills: &[0, !MULTI_BSSID_ENABLE_MASK],
        why: "the MAC has one BSSID: with several the vendor writes nothing, and ours is not called",
    },
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &[
        "whether there is a set of BSSIDs is not asked of the MAC",
        "nothing is read back for a log",
    ],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    Hosted(indicator): Hosted,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let indicator = match indicator {
        Some(indicator) => Some(Index::try_from_byte(indicator).ok_or("an exponent below nine")?),
        None => None,
    };
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            mac.set_co_hosted_bss(indicator);
        },
    );
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's, computed from the vendor's steps:
///
/// 1. **Whether there is a set of BSSIDs is not asked of the MAC**: the vendor reads the word first and
///    does nothing where its set's bit stands. Ours is told by its caller, whose network is in the one or
///    in the other. SOURCE: IEEE Std 802.11-2024, 11.1.3.8.1, by which an access point with such a set
///    announces no co-hosted one.
/// 2. **Nothing is read back for a log.** Behind his last store the vendor reads the word once more
///    and gives a bit of it to `wifi_log`. SOURCE: Blobray `function-records` of
///    `hal_he_set_co_hosted_bss` on `pin:esp32s31/libpp`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let last_store = vendor.iter().rposition(
        |step| matches!(step, Step::Access(access) if access.direction == Direction::Write),
    );
    let mut steps = vendor.to_vec();
    if let Some(last) = last_store {
        steps.truncate(last.saturating_add(1));
    }
    steps.into_iter().skip(1).collect()
}
