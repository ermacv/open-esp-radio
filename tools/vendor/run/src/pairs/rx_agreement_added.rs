//! The pair of `hal_agreement_add_rx_ba`: a receive agreement of a station written into its entry,
//! against ours (`writes::add_agreement`), in the four entries that the vendor gives a station and in
//! the four behind them, which ours gives it too.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::he_buffer_status_control as status;
use oer_portable_machine_model::{Access, Direction, JournalLog, Width, offset};
use oer_portable_values_address_space::{Address, Image as Space};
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
use super::{Devices, Made, Pair, Start, Step, Structures};

/// The entry of the agreement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry(u8);

const ENTRIES: [Entry; 8] = [
    Entry(0),
    Entry(1),
    Entry(2),
    Entry(3),
    Entry(4),
    Entry(5),
    Entry(6),
    Entry(7),
];
const TID: u32 = 5;
const START: u32 = 0x123;
/// The window of every agreement of the port, as the vendor's.
const WINDOW: u32 = 64;
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 9];
/// Where the vendor's peer address lies.
const PEER_AT: Address<Space> = Address::new(0xfff8_0000);

/// The pair.
pub const PAIR: Pair<Entry> = Pair {
    name: "rx-agreement-added",
    vendor: "hal_agreement_add_rx_ba",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::add_agreement",
    start: Start::Mac,
    first: None,
    arguments: |Entry(entry)| {
        vec![
            (Reg::A0, entry.into()),
            // The station's interface.
            (Reg::A1, 0),
            (Reg::A2, PEER_AT.get()),
            (Reg::A3, TID),
            (Reg::constant::<14>(), START),
            (Reg::constant::<15>(), WINDOW),
        ]
    },
    // The peer's address, and the vendor's log, which returns.
    structures: Some(Structures {
        given: |_| {
            let mut given = super::mac_start::operating_system();
            given.push(super::structure(PEER_AT, &[(0, &PEER)]));
            given
        },
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &ENTRIES,
    fill: 0x0000_0202,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &[
        "every store follows a read of its word",
        "nothing is read back for a log",
        "the MAC counts the TID, behind the entry",
    ],
    expected: super::Expected::Call(expected),
};

fn run_ours<'c>(
    Entry(entry): Entry,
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
    let at = Index::<8>::try_from_byte(entry).ok_or("the bank has the entry")?;
    with_mac(log, memories, |registers| {
        writes::add_agreement(
            &mut WifiMacHal::over(registers),
            VifRole::Station,
            AgreementAt::at(at),
            &agreement,
        );
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's `hal_agreement_add_rx_ba`, computed from the vendor's steps:
/// every store is the vendor's, in its order, in each of the eight entries. The vendor's function
/// takes any of them, and its caller gives a station the first four; that ours gives it eight is
/// the owner's word, 2026-12-24.
///
/// 1. **Every store follows a read of its word**, where the vendor stores the peer's words, the
///    bitmaps and the last control word whole. A read of these changes nothing.
/// 2. **Nothing is read back for a log.** Behind its last store the vendor reads seven words and
///    gives them to `wifi_log`.
/// 3. **The MAC counts the TID, behind the entry**: one read of `HE_BUFFER_STATUS_CONTROL`, then a change
///    of it, the steps of the vendor's `hal_he_set_tid_bitmap`. He calls it for the agreement by which
///    the station transmits, on an HE link, and never for this one: `ht_recv_action_ba_addba_response`
///    is its one caller. So ours departs from him for an HE link and for an HT one, and this item comes
///    from our decision. An MU-BAR asks the recipient for its BlockAck, the recipient shall answer
///    (IEEE Std 802.11-2024, 26.4.5), and the MAC does so only for a TID that it counts; a station
///    joined by HT answers nothing with it. SOURCE: `HW_WIFIMAC_TRIGGER_ANSWERS_20261224`,
///    `HW_WIFIMAC_TRIGGER_TID_OF_HT_IS_SILENT_20261227`; Blobray `callers` of `hal_he_set_tid_bitmap`
///    on `pin:esp32s31/libnet80211` and `libpp`; the owner's word, 2026-12-27.
///
/// SOURCE: Blobray `function-records` of `hal_agreement_add_rx_ba` on `pin:esp32s31/libpp`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let mut expected = stores_behind_reads(vendor, PAIR.fill);
    expected.extend(counts(
        PAIR.fill,
        status::TRIGGER_BASED_TID_5_ENABLED_MASK,
        0,
    ));
    expected
}

/// The steps by which our MAC counts a TID, its bits `set` or `cleared`, over a word that holds `held`.
pub(super) fn counts(held: u32, set: u32, cleared: u32) -> [Step; 3] {
    [
        (Direction::Read, held),
        (Direction::Read, held),
        (Direction::Write, held & !cleared | set),
    ]
    .map(|(direction, value)| {
        Step::Access(Access {
            region: words::REGION,
            offset: offset!(status::OFFSET),
            width: Width::Word,
            direction,
            value,
        })
    })
}

/// Every store of the vendor's, each behind a read of its word, which held `fill`.
pub(super) fn stores_behind_reads(vendor: &[Step], fill: u32) -> Vec<Step> {
    let accesses = || {
        vendor.iter().filter_map(|step| match step {
            Step::Access(access) => Some(*access),
            _ => None,
        })
    };
    let mut expected: Vec<Access> = Vec::new();
    for write in accesses().filter(|access| access.direction == Direction::Write) {
        // The word before the store: what our last store of it left, or what lay there.
        let before = expected
            .iter()
            .rev()
            .find(|access| access.offset == write.offset)
            .map_or(fill, |access| access.value);
        expected.push(Access {
            direction: Direction::Read,
            value: before,
            ..write
        });
        expected.push(write);
    }
    expected.into_iter().map(Step::Access).collect()
}
