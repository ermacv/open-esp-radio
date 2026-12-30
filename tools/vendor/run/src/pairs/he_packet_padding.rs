//! The pair of `hal_he_set_packet_padding_us`: the packet padding of the five constellations, against
//! ours (`Mac::set_he_packet_padding`), with one padding for all and with one for each.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::he_packet_padding::{
    BPSK_DURATION_MASK, QAM16_DURATION_MASK, QAM64_DURATION_MASK, QAM256_DURATION_MASK,
    QPSK_DURATION_MASK,
};
use oer_ip_espressif_wifi_mac_block::with_open;
use oer_ip_espressif_wifi_mac_block::{MacHePacketPadding, MacHePacketPaddings};
use oer_portable_machine_model::{Direction, JournalLog, RawAccess};

use super::{Devices, Made, Pair, Start, Step};

use MacHePacketPadding::{None as No, Us8, Us16};

/// What the peer asks for: of BPSK, QPSK, 16-QAM, 64-QAM and 256-QAM. The vendor is given the
/// first's, his one number for all five.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Asked([MacHePacketPadding; 5]);

const CASES: [Asked; 5] = [
    Asked([No; 5]),
    Asked([Us8; 5]),
    Asked([Us16; 5]),
    Asked([No, Us8, Us8, Us16, Us16]),
    Asked([Us16, No, Us8, No, Us8]),
];

const fn micros(padding: MacHePacketPadding) -> u32 {
    match padding {
        No => 0,
        Us8 => 8,
        Us16 => 16,
    }
}

/// What every word holds as the pair begins.
const FILL: u32 = u32::MAX;

/// The pair.
pub const PAIR: Pair<Asked> = Pair {
    name: "he-packet-padding",
    vendor: "hal_he_set_packet_padding_us",
    ours: "oer_ip_espressif_wifi_mac_block::Mac::set_he_packet_padding",
    start: Start::Mac,
    first: None,
    arguments: |Asked([bpsk, ..])| vec![(Reg::A0, micros(bpsk))],
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    fills: &[FILL],
    models: super::as_written,
    run_ours,
    answered: &[],
    differences: &["each constellation has the padding that the peer asks for it"],
    expected: super::Expected::Case(expected),
};

fn run_ours<'c>(
    Asked([bpsk, qpsk, qam16, qam64, qam256]): Asked,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    with_open(
        log,
        oer_soc_espressif_esp32s31_testing_models::regions::wifi_mac::Instance,
        |mac| {
            mac.set_he_packet_padding(MacHePacketPaddings {
                bpsk,
                qpsk,
                qam16,
                qam64,
                qam256,
            });
        },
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

/// How ours differs from the vendor's `hal_he_set_packet_padding_us`, computed from the vendor's steps:
///
/// 1. **Each constellation has the padding that the peer asks for it**, where the vendor stores one
///    number in all five fields. The accesses and their order are the vendor's; in each store the
///    one field has another number, and each read finds what ours stored before it. With one padding
///    for all, ours is the vendor's exactly. SOURCE: IEEE Std 802.11-2024, 26.12 and Table 26-13;
///    the owner's word, 2026-12-27.
fn expected(Asked(asked): Asked, vendor: &[Step]) -> Vec<Step> {
    let mut stored = asked.into_iter().zip(FIELDS);
    let mut word = FILL;
    let mut ours = Vec::new();
    for step in vendor {
        ours.push(match step {
            Step::Access(access) => {
                if access.direction == Direction::Write
                    && let Some((padding, field)) = stored.next()
                {
                    let number = micros(padding).wrapping_shl(field.trailing_zeros());
                    word = word & !field | number;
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
