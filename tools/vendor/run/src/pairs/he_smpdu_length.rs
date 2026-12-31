//! The pair of `ppCalTxHESMPDULength`: the length of a frame that goes alone in an HE SU PPDU, as an S-MPDU, which the
//! queue's program tells the MAC as the PPDU's `APEP_LENGTH`.
//!
//! The vendor's function takes the frame as its descriptor block, which names the frame's flags and its DMA descriptor,
//! and through that its TX metadata entry, whose first word holds the octets of the MPDU with its MIC and FCS. SOURCE:
//! Blobray `function-records` of `ppCalTxHESMPDULength`, `ppCalDeliNum`, `ppCalSubFrameLength` and
//! `he_get_min_subframe_len_static` on `pin:esp32s31/libpp`, for every offset below.
//!
//! **What no case runs**: a frame shorter than the least that the peer takes, behind which the vendor's puts empty
//! delimiters (`ppCalDeliNum`), and one that asks the MAC for an HE Control, for which it counts four octets more.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::{Memory, Reg, Segment};
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_wifi_mac_block::{MacHeApepLength, TxMic, TxPsdu};
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_values_address_space::{Address, Image as Space};
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

use super::{Answers, Devices, Made, Pair, Start, Step, Structures, structure, unused};

/// One case: the octets of the MPDU with its FCS.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Case {
    pub psdu: PsduOctets,
}

/// Every remainder by four, of a short frame, of one between and of a full one.
const CASES: [Case; 12] = {
    let mut cases = [Case {
        psdu: PsduOctets::ZERO,
    }; 12];
    let mut at = 0_u32;
    let mut rest: &mut [Case] = &mut cases;
    while let Some((next, left)) = rest.split_first_mut() {
        let shortest = match at / 4 {
            0 => 253,
            1 => 624,
            _ => 1_535,
        };
        *next = Case {
            psdu: PsduOctets::new(at % 4 + shortest),
        };
        at = at.saturating_add(1);
        rest = left;
    }
    cases
};

/// The pair.
pub const PAIR: Pair<Case> = Pair {
    name: "he-smpdu-length",
    vendor: "ppCalTxHESMPDULength",
    ours: "oer_ip_espressif_wifi_mac_block::MacHeApepLength::of_smpdu",
    start: Start::Mac,
    first: None,
    arguments: |_| vec![(Reg::A0, FRAME.get())],
    structures: Some(Structures {
        given,
        left: |_: &Memory| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: Answers::Compared,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &["the padding of the subframe is not counted"],
    expected: super::Expected::Case(expected),
};

/// Where the vendor's structures lie, outside every segment of the image: the frame's descriptor block, its flags, its
/// DMA descriptor and its buffer, which begins with the entry.
const FRAME: Address<Space> = Address::new(0xfffd_1000);
const FLAGS: Address<Space> = Address::new(0xfffd_2000);
const DESCRIPTOR: Address<Space> = Address::new(0xfffd_3000);
const BUFFER: Address<Space> = Address::new(0xfffd_4000);

/// The frame of `case` as the vendor's has it when it is about to send it:
///
/// - its descriptor block: its DMA descriptor at +4, its flags at +52;
/// - its flags: bit 31, by which the least length is HE's; the rate's code at +12, 26 for HE-MCS 0; at +47 the guard
///   interval's, 0.8 us; bit 15 of +48 clear, for it goes without DCM. The function sets marks at +42 and +50;
/// - its DMA descriptor: its buffer at +4;
/// - the entry: the octets in the low fourteen bits of its first word; at +7 no HE Control asked for.
fn given(case: Case) -> Vec<Segment> {
    vec![
        structure(
            FRAME,
            &[
                (4, &DESCRIPTOR.get().to_le_bytes()),
                (52, &FLAGS.get().to_le_bytes()),
            ],
        ),
        structure(
            FLAGS,
            &[
                (0, &(1_u32 << 31).to_le_bytes()),
                (12, &[26]),
                (47, &[0]),
                (48, &[0; 4]),
            ],
        ),
        structure(
            DESCRIPTOR,
            &[(0, unused(4)), (4, &BUFFER.get().to_le_bytes())],
        ),
        structure(BUFFER, &[(0, &case.psdu.get().to_le_bytes()), (7, &[0])]),
    ]
}

/// The models: neither side asks a device anything.
fn models(_case: Case) -> Devices {
    PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        super::written(),
    )
}

/// The octets of the FCS, which a lay counts by itself.
const FCS: u32 = 4;
/// The octets of ours that hold every case's MPDU.
const ROOM: usize = 1_600;

/// Ours: the length that the program of a lone frame is made with.
fn run_ours<'c>(
    case: Case,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<Made, String> {
    let mpdu = case
        .psdu
        .get()
        .checked_sub(FCS)
        .and_then(|octets| usize::try_from(octets).ok())
        .and_then(|octets| Length::<ROOM>::new(octets).ok())
        .ok_or("the case's MPDU is no frame of the buffer")?;
    let length = MacHeApepLength::of_smpdu(TxPsdu::of(mpdu, TxMic::None));
    Ok(Made {
        begins: 0,
        entries: log.entries().len(),
        left: vec![Step::Answer(length.get().into())],
    })
}

/// The octets of a subframe's delimiter.
const DELIMITER: u32 = 4;

/// How ours differs from the vendor's, computed from its answer: **the padding of the subframe is not counted**. The
/// vendor's is the MPDU filled to a multiple of four and its delimiter; ours is the MPDU as it is and its delimiter, as
/// both count the last subframe of an aggregate's A-MPDU by the MAC. The MAC pads the subframe itself, as far as the PSDU
/// has room (IEEE Std 802.11-2024, 10.12.6). By the vendor's length a PPDU whose padding ends with its PSDU is broken on
/// the air. SOURCE: `HW_WIFIMAC_S_MPDU_BY_ITS_PADDED_LENGTH_BREAKS_20261231`.
///
/// An answer that is not the vendor's reading of the case's octets is expected as it is, and the pair parts on it.
fn expected(case: Case, vendor: &[Step]) -> Vec<Step> {
    let octets = case.psdu.get();
    let filled = octets.next_multiple_of(4).saturating_add(DELIMITER);
    vendor
        .iter()
        .map(|step| match *step {
            Step::Answer(answer) if answer == filled => {
                Step::Answer(octets.saturating_add(DELIMITER))
            }
            step => step,
        })
        .collect()
}

#[cfg(test)]
mod tests;
