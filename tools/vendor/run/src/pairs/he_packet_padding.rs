//! The pair of `hal_he_set_packet_padding_us`: the packet padding of the five constellations, which the vendor's station
//! writes as its access point asks for it, against the one that our MAC's start writes (`Mac::set_he_packet_padding`).

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::he_packet_padding::{
    BPSK_DURATION_MASK, QAM16_DURATION_MASK, QAM64_DURATION_MASK, QAM256_DURATION_MASK,
    QPSK_DURATION_MASK,
};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess};

use super::{Devices, Made, Pair, Start, Step};

/// What the vendor is asked for: none, 8 us or 16 us.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Asked(u32);

const CASES: [Asked; 3] = [Asked(0), Asked(8), Asked(16)];

/// The pair.
pub const PAIR: Pair<Asked> = Pair {
    name: "he-packet-padding",
    vendor: "hal_he_set_packet_padding_us",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::set_he_packet_padding",
    start: Start::Mac,
    first: None,
    arguments: |Asked(micros)| vec![(Reg::A0, micros)],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["the padding is the longest, whatever the peer asks for"],
    expected: super::Expected::from_the_start(expected),
};

fn run_ours<'c>(
    _asked: Asked,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| mac.set_he_packet_padding(),
    );
    Ok(Made::accesses(log))
}

/// The fields in the order in which the vendor writes them.
const FIELDS: [u32; 5] = [
    BPSK_DURATION_MASK,
    QPSK_DURATION_MASK,
    QAM16_DURATION_MASK,
    QAM64_DURATION_MASK,
    QAM256_DURATION_MASK,
];

/// The longest that a receiver may ask for, in microseconds.
const LONGEST: u32 = 16;

/// How ours differs from the vendor's `hal_he_set_packet_padding_us`, computed from the vendor's steps:
///
/// 1. **The padding is the longest, whatever the peer asks for**: each store has 16 us in its field, and each read finds what
///    ours stored before it; the accesses and their order are the vendor's. One word serves the peers of a station and of an
///    access point, so the MAC's start writes it ([`super::mac_start`]) and neither an association nor a leave does, where the
///    vendor's station writes what its access point asks for at each association. SOURCE: IEEE Std 802.11-2024, 27.3.13 (a longer
///    extension is allowed); the owner's word, 2027-01-01.
fn expected(fill: u32, vendor: &[Step]) -> Vec<Step> {
    let mut stored = FIELDS.into_iter();
    let mut word = fill;
    let mut ours = Vec::new();
    for step in vendor {
        ours.push(match step {
            Step::Access(access) => {
                if access.direction == Direction::Write
                    && let Some(field) = stored.next()
                {
                    word = word & !field | LONGEST.wrapping_shl(field.trailing_zeros());
                }
                Step::Access(RawAccess {
                    value: word,
                    ..*access
                })
            }
            other => *other,
        });
    }
    ours
}

/// The changes of the word by [`Mac::set_he_packet_padding`](oer_ip_espressif_wifi_mac_block::Mac::set_he_packet_padding):
/// a field, and its value.
pub(super) fn of_the_start() -> [(u32, u32); 5] {
    FIELDS.map(|field| (field, LONGEST.wrapping_shl(field.trailing_zeros())))
}
