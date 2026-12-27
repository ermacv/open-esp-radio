//! The two pairs of the access point's bank of receive agreements, whose entries one window of words
//! stages: `hal_agreement_add_extra_softap_rx_ba` and `hal_agreement_del_extra_softap_rx_ba`, against
//! ours (`writes::add_agreement`, `writes::end_agreement`) for an access point.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_portable_machine_model::{Access, Direction, JournalLog};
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
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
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
const PEER: [u8; 6] = [2, 0x34, 0x56, 0x78, 0x9a, 0xbc];
/// Where the vendor's peer address lies.
const PEER_AT: Address<Space> = Address::new(0xfff8_0000);

/// The pair of an agreement begun.
pub const ADDED: Pair<Entry> = Pair {
    name: "second-bank-added",
    vendor: "hal_agreement_add_extra_softap_rx_ba",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::add_agreement",
    start: Start::Mac,
    first: None,
    arguments: |Entry(entry)| {
        vec![
            (Reg::A0, entry.into()),
            // The access point's interface.
            (Reg::A1, 1),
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
    fill: u32::MAX,
    models: super::mac_quiet::models,
    run_ours: run_added,
    answered: &[],
    differences: &["every store follows a read of its word"],
    expected: super::Expected::Call(expected),
};

/// The pair of an agreement's end.
pub const ENDED: Pair<Entry> = Pair {
    name: "second-bank-ended",
    vendor: "hal_agreement_del_extra_softap_rx_ba",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::end_agreement",
    arguments: |Entry(entry)| vec![(Reg::A0, entry.into())],
    run_ours: run_ended,
    ..ADDED
};

fn at(Entry(entry): Entry) -> Result<AgreementAt, String> {
    Index::<8>::try_from_byte(entry)
        .map(AgreementAt::at)
        .ok_or_else(|| "the bank has the entry".to_owned())
}

fn run_added<'c>(
    entry: Entry,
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
    let at = at(entry)?;
    with_mac(log, memories, |registers| {
        writes::add_agreement(registers, VifRole::AccessPoint, at, &agreement);
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

fn run_ended<'c>(
    entry: Entry,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let at = at(entry)?;
    with_mac(log, memories, |registers| {
        writes::end_agreement(registers, VifRole::AccessPoint, at, Tid::constant::<5>());
    })
    .map_err(|error| format!("{error:?}"))?;
    Ok(Made::accesses(log))
}

/// How ours differs from the vendor's two functions, computed from the vendor's steps:
///
/// **Every store follows a read of its word**, where the vendor stores the peer's words, the bitmaps
/// and the last control word whole: a word that is no whole store of the model's is changed over what
/// it holds, as in the pair `rx-agreement-added`. A read of these changes nothing. What the vendor
/// reads himself, ours reads in its place.
///
/// SOURCE: Blobray `function-records` of both on `pin:esp32s31/libpp`.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let mut expected: Vec<Access> = Vec::new();
    let accesses = vendor.iter().filter_map(|step| match step {
        Step::Access(access) => Some(*access),
        _ => None,
    });
    for access in accesses {
        let behind_its_read = expected
            .last()
            .is_some_and(|last| last.offset == access.offset && last.direction == Direction::Read);
        if access.direction == Direction::Write && !behind_its_read {
            let held = expected
                .iter()
                .rev()
                .find(|made| made.offset == access.offset)
                .map_or(ADDED.fill, |made| made.value);
            expected.push(Access {
                direction: Direction::Read,
                value: held,
                ..access
            });
        }
        expected.push(access);
    }
    expected.into_iter().map(Step::Access).collect()
}
