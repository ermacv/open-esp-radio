//! The pair of `hal_he_set_multi_bssid`, by which the MAC is told of the set of BSSIDs that the station's
//! network is in, against ours (`Mac::join_bssid_set`).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::rx_control;
use oer_ip_espressif_wifi_mac_block::{MacBssidSet, with_open};
use oer_portable_machine_model::{JournalLog, offset};
use oer_portable_values_bounded::Index;

use super::{Devices, Made, Pair, Start, Step, Structures};

/// A network of a set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    /// The Max BSSID Indicator less one.
    indicator: Index<8>,
    /// The network's index in the set.
    index: u8,
    /// The last octet of the BSSID that sends the beacon.
    transmitted: u8,
}

impl Case {
    const fn of<const LESS_ONE: usize>(index: u8, transmitted: u8) -> Self {
        Self {
            indicator: Index::constant::<LESS_ONE>(),
            index,
            transmitted,
        }
    }
}

/// Each size, with the network that sends the beacon and with another, the last of its set among them.
const CASES: [Case; 14] = [
    Case::of::<0>(0, 0x00),
    Case::of::<0>(1, 0x54),
    Case::of::<1>(0, 0xff),
    Case::of::<1>(3, 0x50),
    Case::of::<2>(0, 0x68),
    Case::of::<2>(5, 0x68),
    Case::of::<3>(9, 0x31),
    Case::of::<4>(31, 0xa7),
    Case::of::<5>(0, 0x40),
    Case::of::<5>(32, 0x40),
    Case::of::<6>(127, 0x80),
    Case::of::<7>(0, 0x01),
    Case::of::<7>(1, 0xff),
    Case::of::<7>(255, 0x00),
];

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "bssid-set",
    vendor: "hal_he_set_multi_bssid",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::join_bssid_set",
    start: Start::Mac,
    first: None,
    arguments: |case| {
        vec![
            (Reg::A0, case.indicator.to_u32().saturating_add(1)),
            (Reg::A1, case.index.into()),
            (Reg::A2, case.transmitted.into()),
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
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["the receive walker's word is not written"],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    case: Case,
    _: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let network = case.transmitted.wrapping_add(case.index);
    let set = MacBssidSet::new(case.indicator, network, case.transmitted);
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| mac.join_bssid_set(set),
    );
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's, computed from the vendor's steps:
///
/// **The receive walker's word is not written.** The vendor first sets bit 17 of `+0x080` for an index
/// that is not zero, or clears it for zero (`ABORT_FRAMES_FROM_TRANS_BSSID`). The word has the walker's
/// enable and its doorbell too, and its one writer is the ring's server, which may run above the task that
/// tells the MAC of the set: a read and a store of this one would lose a doorbell between them. Whether
/// the station wants the bit is not known, for it needs the beacons of that BSSID. Every other access and
/// their order are the vendor's. SOURCE: Blobray `function-records` of `hal_he_set_multi_bssid` and
/// `hal_mac_rx_set_abort_frames_from_transbss` on `pin:esp32s31/libpp`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    vendor
        .iter()
        .copied()
        .filter(|step| {
            !matches!(step, Step::Access(access) if access.offset == offset!(rx_control::OFFSET))
        })
        .collect()
}
