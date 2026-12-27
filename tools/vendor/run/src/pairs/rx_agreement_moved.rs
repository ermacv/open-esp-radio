//! The pair of `hal_agreement_clr_rx_ba`: a running receive agreement moved to another window,
//! against ours, which ends the agreement and adds it again (`writes::end_agreement`, then
//! `writes::add_agreement`), one form for both banks.

use std::collections::BTreeMap;

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::{
    he_buffer_status_control as status, rx_block_ack_agreement_update,
    rx_block_ack_entry_bitmap_high_load, rx_block_ack_entry_bitmap_low_load,
    rx_block_ack_entry_control, rx_block_ack_entry_peer_head,
    rx_block_ack_entry_peer_tail_and_policy, rx_block_ack_entry_start_sequence_load,
};
use oer_portable_machine_model::{Access, Direction, JournalLog, Width, offset};
use oer_portable_values_address_space::Offset;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AgreementAt, SupportedBlockAck, SupportedTid, VifRole,
};
use oer_protocols_ieee80211_wire::{
    block_ack::frame::WindowWithin, qos::Tid, sequence::SequenceNumber,
};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::{with_mac, words};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;

use super::rates::Minted;
use super::rx_agreement_added::counts;
use super::{Devices, Made, Pair, Start, Step, Structures};

/// The agreement of TID 5 in the first entry, moved to begin at 0x123.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Moved;

const CASES: [Moved; 1] = [Moved];
const TID: u32 = 5;
const START: u32 = 0x123;
/// The window of every agreement of the port, as the vendor's.
const WINDOW: u32 = 64;
/// What each word of the entry holds before: the peer of [`PEER`], the station's interface.
const RUNNING: u32 = 0x0000_0202;
const PEER: [u8; 6] = [2, 2, 0, 0, 2, 2];

/// The pair.
pub const PAIR: Pair<Moved> = Pair {
    name: "rx-agreement-moved",
    vendor: "hal_agreement_clr_rx_ba",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::add_agreement",
    start: Start::Mac,
    first: None,
    arguments: |_| {
        vec![
            (Reg::A0, 0),
            (Reg::A1, TID),
            (Reg::A2, START),
            (Reg::A3, WINDOW),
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
    fill: RUNNING,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &[
        "the agreement is ended and added again",
        "every store follows a read of its word",
        "the MAC does not count the TID between the two",
    ],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    _case: Moved,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let agreement = SupportedBlockAck::<Minted>::new(
        IndividualAddress::new(Eui48::new(PEER)).ok_or("the peer is a station")?,
        SupportedTid::new(Tid::constant::<5>()).ok_or("the MAC has the TID")?,
        SequenceNumber::new(0x123).ok_or("a sequence number")?,
        WindowWithin::<64>::WHOLE,
    );
    let at = AgreementAt::at(Index::<1>::FIRST);
    with_mac(log, memories, |registers| {
        let mut mac = WifiMacHal::over(registers);
        writes::end_agreement(&mut mac, VifRole::Station, at, Tid::constant::<5>());
        writes::add_agreement(&mut mac, VifRole::Station, at, &agreement);
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// From a word of the bank's first element to the same of its last, which is the first agreement's.
const TO_LAST: usize = (rx_block_ack_entry_control::COUNT - 1) * rx_block_ack_entry_control::STRIDE;

const CONTROL: Offset = offset!(rx_block_ack_entry_control::OFFSET + TO_LAST);
const PEER_HEAD: Offset = offset!(rx_block_ack_entry_peer_head::OFFSET + TO_LAST);
const PEER_TAIL_AND_WINDOW: Offset =
    offset!(rx_block_ack_entry_peer_tail_and_policy::OFFSET + TO_LAST);
const START_LOAD: Offset = offset!(rx_block_ack_entry_start_sequence_load::OFFSET + TO_LAST);
const BITMAP_LOW: Offset = offset!(rx_block_ack_entry_bitmap_low_load::OFFSET + TO_LAST);
const BITMAP_HIGH: Offset = offset!(rx_block_ack_entry_bitmap_high_load::OFFSET + TO_LAST);
const UPDATE: Offset = offset!(rx_block_ack_agreement_update::OFFSET);

/// The control word's bits 30 and 31.
const VALID: u32 = 1 << 30;
const WRITE: u32 = 1 << 31;

/// How ours differs from the vendor's `hal_agreement_clr_rx_ba`, computed from the vendor's
/// steps: every word of the entry ends as the vendor's leaves it, and what lies between is ours.
///
/// 1. **The agreement is ended and added again.** The vendor moves the entry in one operation,
///    whose first step is the zero store of the control word, so that its entry is out of force
///    from there to its last step as ours is: a move without a gap is no gain of it. Ours is the end
///    of an agreement (`hal_agreement_del_rx_ba`) and the addition of one, the one form of both
///    banks, and so writes the bitmaps and the control word twice, and the peer again.
///    SOURCE: Blobray `function-records` of `hal_agreement_clr_rx_ba` and
///    `hal_agreement_del_rx_ba` on `pin:esp32s31/libpp`.
/// 2. **Every store follows a read of its word**, where the vendor stores the control word and the
///    bitmaps whole. A read of these changes nothing. SOURCE: the same.
/// 3. **The MAC does not count the TID between the two**, as at the end of an agreement and at the
///    addition of one (the pairs `rx-agreement-ended` and `rx-agreement-added`, with the reason).
fn expected(vendor: &[Step]) -> Vec<Step> {
    // What the vendor's operation leaves in `offset`, or what lay there before it.
    let left = |offset: Offset| {
        vendor
            .iter()
            .rev()
            .find_map(|step| match step {
                Step::Access(access)
                    if access.offset == offset && access.direction == Direction::Write =>
                {
                    Some(access.value)
                }
                _ => None,
            })
            .unwrap_or(RUNNING)
    };
    let end = [
        (CONTROL, RUNNING & !VALID),
        (BITMAP_LOW, 0),
        (BITMAP_HIGH, 0),
        (CONTROL, RUNNING & !VALID | WRITE),
        (CONTROL, 0),
    ];
    let addition = [
        (PEER_HEAD, left(PEER_HEAD)),
        (PEER_TAIL_AND_WINDOW, left(PEER_TAIL_AND_WINDOW)),
        (START_LOAD, left(START_LOAD)),
        (CONTROL, 0),
        (BITMAP_LOW, left(BITMAP_LOW)),
        (BITMAP_HIGH, left(BITMAP_HIGH)),
        (UPDATE, left(UPDATE)),
        (CONTROL, left(CONTROL)),
    ];
    let mut held = BTreeMap::new();
    let mut entry = |stores: &[(Offset, u32)]| -> Vec<Step> {
        stores
            .iter()
            .flat_map(|&(offset, value)| {
                let before = held.insert(offset.get(), value).unwrap_or(RUNNING);
                [(Direction::Read, before), (Direction::Write, value)].map(|(direction, value)| {
                    Step::Access(Access {
                        region: words::REGION,
                        offset,
                        width: Width::Word,
                        direction,
                        value,
                    })
                })
            })
            .collect()
    };
    let bit = status::TRIGGER_BASED_TID_5_ENABLED_MASK;
    let mut expected = counts(RUNNING, 0, bit).to_vec();
    expected.extend(entry(&end));
    expected.extend(entry(&addition));
    expected.extend(counts(RUNNING & !bit, bit, 0));
    expected
}
