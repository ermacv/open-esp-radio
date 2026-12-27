//! The pair of `wDev_Insert_KeyEntry`: a CCMP key written into its entry and its interface's cipher
//! switched on, against ours (`LinkWrites::install_pairwise`, `LinkWrites::install_group`), in the
//! entries that the port gives its keys.

use oer_analysis_journal_run::planes::Mark;
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_wifi_mac_block::registers::{
    entry_key_word_0, entry_key_word_1, entry_key_word_2, entry_key_word_3, entry_key_word_4,
    entry_key_word_5, entry_key_word_6, entry_key_word_7, entry_peer_control, entry_peer_low,
    key_valid_bitmap,
};
use oer_portable_machine_model::{
    Access, AsWritten, Direction, JournalLog, Unmarked, Width, offset,
};
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, ChainKey, GroupAt, InterfaceProtection, PairwiseAt, ReceiveRule, Receives,
    StationReceive, SupportedFilter, VifRole,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::security::Spp;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

use super::rates::Minted;
use super::{Devices, Made, Pair, Start, Step, Structures};

/// Whose key it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Whose {
    /// The peer's, at this place of the interface.
    Pairwise(usize),
    /// The group's, under this Key ID, at this place of the interface.
    Group { place: usize, key_id: u8 },
}

/// A key as each side is given it: the vendor by its entry's number, ours by its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Installed {
    role: VifRole,
    whose: Whose,
    entry: u32,
}

const fn installed(role: VifRole, whose: Whose, entry: u32) -> Installed {
    Installed { role, whose, entry }
}

const fn group(place: usize, key_id: u8) -> Whose {
    Whose::Group { place, key_id }
}

/// Each range of the port's entries by its ends.
const CASES: [Installed; 7] = [
    installed(VifRole::Station, group(0, 1), 0),
    installed(VifRole::Station, group(1, 2), 1),
    installed(VifRole::AccessPoint, group(0, 1), 2),
    installed(VifRole::AccessPoint, group(1, 2), 3),
    installed(VifRole::Station, Whose::Pairwise(0), 4),
    installed(VifRole::AccessPoint, Whose::Pairwise(0), 8),
    installed(VifRole::AccessPoint, Whose::Pairwise(14), 22),
];

/// Every octet another, the first with its top bit clear and the last with it set.
const KEY: [u8; 16] = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe,
];
const PEER: [u8; 6] = [0x02, 0x91, 0xa2, 0xb3, 0xc4, 0xd5];
/// Where the vendor's address and key lie: the address as far from a word's start as the octets of
/// his stack that he copies it to, for the run refuses a word that lies across two.
const ADDRESS_IN: Address<Space> = Address::new(0xfff8_0000);
const ADDRESS_AT: Address<Space> = Address::new(0xfff8_0003);
const KEY_AT: Address<Space> = Address::new(0xfff8_1000);
/// The vendor's number of CCMP.
const CCMP: u32 = 3;

/// The pair.
pub const PAIR: Pair<Installed> = Pair {
    name: "key-installed",
    vendor: "wDev_Insert_KeyEntry",
    ours: "oer_soc_espressif_esp32s31_drivers_radio_ieee80211::writes::LinkWrites::install_pairwise",
    start: Start::Mac,
    first: None,
    arguments: |case| {
        vec![
            (Reg::A0, CCMP),
            (
                Reg::A1,
                match case.role {
                    VifRole::Station => 0,
                    VifRole::AccessPoint => 1,
                },
            ),
            (
                Reg::A2,
                match case.whose {
                    Whose::Pairwise(_) => 0,
                    Whose::Group { key_id, .. } => key_id.into(),
                },
            ),
            (Reg::A3, ADDRESS_AT.get()),
            (Reg::constant::<14>(), case.entry),
            (Reg::constant::<15>(), KEY_AT.get()),
            (Reg::constant::<16>(), 16),
            // Of context two's word alone, which neither interface has.
            (Reg::constant::<17>(), 0),
        ]
    },
    structures: Some(Structures {
        given: |case| {
            vec![
                super::structure(ADDRESS_IN, &[(3, &address(case))]),
                super::structure(KEY_AT, &[(0, &KEY)]),
            ]
        },
        left: |_| Vec::new(),
    }),
    pointers: &[],
    data: &[],
    // The ninth argument, whether the A-MSDU-present bit is authenticated, lies above the run's
    // stack, in the ROM's zeroed RAM: it is not.
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    // Ones and zeros among the entries' validity and in the word that is changed by a part. The
    // validity's bits above the last entry are zero, as they are after the MAC's reset.
    fill: 0x01a5_a5a5,
    models: super::mac_quiet::models,
    run_ours,
    answered: &[],
    differences: &[
        "the entry's ten words are zeroed first",
        "the entry is valid once its key is whole",
        "a group's key lies in the entry of its place, not of its Key ID",
    ],
    expected: super::Expected::Call(expected),
};

/// The address in the entry: a pairwise key's peer, a group key's as ours chooses it.
const fn address(case: Installed) -> [u8; 6] {
    match case.whose {
        Whose::Pairwise(_) => PEER,
        Whose::Group { .. } => [0xff; 6],
    }
}

fn run_ours<'c>(
    case: Installed,
    _counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
    memories: RadioMemories,
) -> Result<Made, String> {
    let individual = |octets| IndividualAddress::new(Eui48::new(octets)).ok_or("a station");
    let own = individual([2, 0, 0, 0, 0, 9])?;
    let peer = individual(PEER)?;
    let receives = match case.role {
        VifRole::Station => Receives::Station(StationReceive::OtherBssManagement),
        VifRole::AccessPoint => Receives::AccessPoint(AccessPointReceive {
            filter: SupportedFilter::new(ReceiveRule::BSS_MEMBER).ok_or("the rule of a BSS")?,
        }),
    };
    let mut writes = LinkWrites::new();
    // The interface up to this key, over words of its own: what the port keeps of it.
    let mut before = JournalLog::<_, Unmarked>::new(AsWritten);
    let words_before = RadioMemories::new(&mut before, 0);
    with_mac(&before, words_before, |registers| {
        writes.set_receive::<Minted, _>(
            registers,
            case.role,
            own,
            (receives, InterfaceProtection::Ccmp128(Spp::NotNegotiated)),
        );
    })
    .map_err(|error| format!("{error:?}"))?;
    let key = Ccmp128Key::new(&KEY);
    with_mac(log, memories, |registers| {
        let mac = registers;
        match case.whose {
            Whose::Pairwise(place) => {
                let at = PairwiseAt::at(Index::<15>::new(place).map_err(|_| "a client's place")?);
                writes.install_pairwise(mac, (case.role, ChainKey::Pairwise(at)), peer, &key);
            }
            Whose::Group { place, key_id } => {
                let at = GroupAt::at(Index::<2>::new(place).map_err(|_| "a group key's place")?);
                let key_id = GroupKeyId::new(key_id).ok_or("a group's Key ID")?;
                writes.install_group(mac, (case.role, ChainKey::Group(at)), key_id, &key);
            }
        }
        Ok::<_, &str>(())
    })
    .map_err(|error| format!("{error:?}"))??;
    Ok(Made::accesses(log))
}

const VALIDITY: Offset = offset!(key_valid_bitmap::OFFSET);
const PEER_LOW: Offset = offset!(entry_peer_low::OFFSET);
/// An entry's words, each from the entry's first.
const WORDS: [usize; 10] = [
    entry_peer_low::OFFSET,
    entry_peer_control::OFFSET,
    entry_key_word_0::OFFSET,
    entry_key_word_1::OFFSET,
    entry_key_word_2::OFFSET,
    entry_key_word_3::OFFSET,
    entry_key_word_4::OFFSET,
    entry_key_word_5::OFFSET,
    entry_key_word_6::OFFSET,
    entry_key_word_7::OFFSET,
];

/// How ours differs from the vendor's `wDev_Insert_KeyEntry`, computed from the vendor's steps:
///
/// 1. **The entry's ten words are zeroed first**, as `hal_crypto_clr_key_entry` zeroes them. The
///    vendor's installation leaves the words it does not write; ours leaves none of an earlier key.
///    This item is ours and not of the steps that were run; the words and their order are those
///    of the pair `key-end`. SOURCE: the same function, Blobray `function-records` on
///    `pin:esp32s31/libpp`.
/// 2. **The entry is valid once its key is whole**: its bit of the validity word is read and stored
///    behind the key's four words, where the vendor's `hal_crypto_set_key_entry` does it between
///    the control word and the key. So no frame is opened under half a key. Every word is left as
///    the vendor leaves it. SOURCE: the owner's word, 2026-12-24; Blobray `function-records` of
///    `hal_crypto_set_key_entry` on `pin:esp32s31/libpp`, the store of the validity and the copy of
///    the key behind it.
/// 3. **A group's key lies in the entry of its place.** The vendor's callers compute the entry of the
///    Key ID, so that a group's key of Key ID 3 lands in the entry of the station's pairwise key. Both
///    sides are given one entry here, so no step shows it: the driver's map (`transmit::entries`) says
///    each entry with its `SOURCE:`. This item comes from our decision.
fn expected(vendor: &[Step]) -> Vec<Step> {
    let accesses = || {
        vendor.iter().filter_map(|step| match step {
            Step::Access(access) => Some(*access),
            _ => None,
        })
    };
    // The vendor's first store is of the entry's first word.
    let entry = accesses().next().map(|access| access.offset);
    let zeroed = WORDS.into_iter().filter_map(|word| {
        let within = Offset::of_usize(word)?.checked_sub(PEER_LOW)?;
        Some(Access {
            region: regions::wifi_mac::REGION,
            offset: entry?.checked_add(within)?,
            width: Width::Word,
            direction: Direction::Write,
            value: 0,
        })
    });
    let key = |access: &Access| {
        entry
            .and_then(|entry| access.offset.checked_sub(entry))
            .and_then(|within| within.checked_add(PEER_LOW))
            .is_some_and(|word| {
                [
                    offset!(entry_key_word_0::OFFSET),
                    offset!(entry_key_word_1::OFFSET),
                    offset!(entry_key_word_2::OFFSET),
                    offset!(entry_key_word_3::OFFSET),
                ]
                .contains(&word)
            })
    };
    let validity = |access: &Access| access.offset == VALIDITY;
    let last_of_the_key = accesses()
        .enumerate()
        .filter(|(_, access)| key(access))
        .last()
        .map(|(at, _)| at);
    let mut expected: Vec<Access> = zeroed.collect();
    for (at, access) in accesses().enumerate() {
        if !validity(&access) {
            expected.push(access);
        }
        if Some(at) == last_of_the_key {
            expected.extend(accesses().filter(validity));
        }
    }
    expected.into_iter().map(Step::Access).collect()
}
