//! Which words of the MAC and of its power bank are an interface's: what its rule, its keys, its
//! agreements and its clock lie in, by the blocks' own geometry.

use core::ops::RangeInclusive;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::TSF_LOAD_REQUEST;
use std::collections::BTreeMap;

use oer_ip_espressif_wifi_mac_block::interface_index;
use oer_ip_espressif_wifi_mac_block::registers::{
    address_high, address_low, bssid_high, bssid_low, dictionaries::Interface, entry_key_word_7,
    entry_peer_low, extra_softap_rx_block_ack_bitmap_high, extra_softap_rx_block_ack_control,
    he_buffer_status_control, interface_control, key_valid_bitmap, policy,
    rx_block_ack_agreement_update, rx_block_ack_entry_bitmap_high_load, rx_block_ack_entry_control,
};
use oer_portable_machine_model::{Access, Direction, Region};
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{ChainKey, GroupAt, PairwiseAt, VifRole};
use oer_soc_espressif_esp32s31_testing_models::regions::{modem_pwr, wifi_mac};

use std::vec::Vec;

use super::Words;
use crate::transmit::entries::entry;

/// The entries of the key table that are of `role`, one bit each.
fn keys(role: VifRole) -> u32 {
    let groups = Index::<2>::every().map(|at| ChainKey::Group(GroupAt::at(at)));
    let pairwise = Index::<15>::every().map(|at| ChainKey::Pairwise(PairwiseAt::at(at)));
    let pairwise = pairwise.take(match role {
        VifRole::Station => 1,
        VifRole::AccessPoint => 15,
    });
    let entries = groups.chain(pairwise).map(|key| entry(role, key).get());
    entries.fold(0, |bits, entry| bits | 1 << entry)
}

/// The element that `offset` lies in, of an array whose first element's words are `first` and whose
/// elements are `stride` octets apart, `count` of them.
fn element(
    offset: usize,
    first: RangeInclusive<usize>,
    (stride, count): (usize, usize),
) -> Option<usize> {
    let from = offset.checked_sub(*first.start())?;
    let within = from % stride <= first.end() - first.start();
    (within && from / stride < count).then_some(from / stride)
}

/// The bits of the word at `offset` of `region` that are of the interface of `role`.
pub(super) fn bits(role: VifRole, region: Region, offset: usize) -> u32 {
    let whole = |mine: bool| if mine { u32::MAX } else { 0 };
    let station = role == VifRole::Station;
    if region == modem_pwr::REGION {
        // The access point's clock. The station's is not started by the port.
        return whole(!station);
    }
    if region != wifi_mac::REGION {
        return 0;
    }
    let bank = interface_index(match role {
        VifRole::Station => Interface::Station,
        VifRole::AccessPoint => Interface::AccessPoint,
    })
    .get();
    let banks = [
        (
            bssid_low::OFFSET..=bssid_high::OFFSET,
            (bssid_low::STRIDE, bssid_low::COUNT),
        ),
        (
            address_low::OFFSET..=address_high::OFFSET,
            (address_low::STRIDE, address_low::COUNT),
        ),
        (
            policy::OFFSET..=policy::OFFSET,
            (policy::STRIDE, policy::COUNT),
        ),
        (
            interface_control::OFFSET..=interface_control::OFFSET,
            (interface_control::STRIDE, interface_control::COUNT),
        ),
    ];
    for (first, geometry) in banks {
        if let Some(of) = element(offset, first, geometry) {
            return whole(of == bank);
        }
    }
    let table = (entry_peer_low::STRIDE, entry_peer_low::COUNT);
    if let Some(at) = element(
        offset,
        entry_peer_low::OFFSET..=entry_key_word_7::OFFSET,
        table,
    ) {
        return whole(keys(role) & 1 << at != 0);
    }
    let agreements =
        rx_block_ack_entry_control::OFFSET..=rx_block_ack_entry_bitmap_high_load::OFFSET;
    let geometry = (
        rx_block_ack_entry_control::STRIDE,
        rx_block_ack_entry_control::COUNT,
    );
    if element(offset, agreements, geometry).is_some() {
        return whole(station);
    }
    match offset {
        key_valid_bitmap::OFFSET => keys(role),
        rx_block_ack_agreement_update::OFFSET | he_buffer_status_control::OFFSET => whole(station),
        extra_softap_rx_block_ack_control::OFFSET
            ..=extra_softap_rx_block_ack_bitmap_high::OFFSET => whole(!station),
        _ => 0,
    }
}

/// Whether the word at `offset` of `region` holds something of an interface, where `held` tells a word
/// of the MAC. Of an interface's words these do not:
///
/// - the words of an entry of the ordinary agreements' bank whose control word is zero: the entry is
///   off, and its end leaves the peer that it had in it, as the vendor's does;
/// - a request: that an entry's words be taken, and that a TSF take the load words;
/// - the window through which the extra bank's entries are written, for which [`extra_agreements`]
///   stands.
///
/// SOURCE(esp32s31): complete `libpp[hal_ampdu.o]::hal_agreement_del_rx_ba`, size `0x72`.
fn holds(region: Region, offset: usize, held: impl Fn(usize) -> u32) -> bool {
    if region != wifi_mac::REGION {
        return offset != TSF_LOAD_REQUEST.get() as usize;
    }
    let first = rx_block_ack_entry_control::OFFSET..=rx_block_ack_entry_bitmap_high_load::OFFSET;
    let (stride, count) = (
        rx_block_ack_entry_control::STRIDE,
        rx_block_ack_entry_control::COUNT,
    );
    let window =
        extra_softap_rx_block_ack_control::OFFSET..=extra_softap_rx_block_ack_bitmap_high::OFFSET;
    match element(offset, first, (stride, count)) {
        Some(at) => held(rx_block_ack_entry_control::OFFSET + at * stride) != 0,
        None => offset != rx_block_ack_agreement_update::OFFSET && !window.contains(&offset),
    }
}

/// The control words of the extra bank's live entries, by their number, as the writes of `log` left
/// them: an entry takes the window's words at a commit.
fn extra_agreements(log: &[Access]) -> BTreeMap<u32, u32> {
    let (mut window, mut entries) = (0, BTreeMap::new());
    let writes = log
        .iter()
        .filter(|at| at.region == wifi_mac::REGION && at.direction == Direction::Write);
    for access in writes {
        match access.offset.get() as usize {
            extra_softap_rx_block_ack_control::OFFSET => window = access.value,
            rx_block_ack_agreement_update::OFFSET
                if access.value & rx_block_ack_agreement_update::EXTRA_SOFTAP_COMMIT_MASK != 0 =>
            {
                let entry = window & extra_softap_rx_block_ack_control::INDEX_MASK;
                if window & extra_softap_rx_block_ack_control::VALID_MASK == 0 {
                    entries.remove(&entry);
                } else {
                    entries.insert(entry, window);
                }
            }
            _ => {}
        }
    }
    entries
}

/// What the hardware holds of the interface of `role`: of `words`, those that are not zero, and of
/// `log`, the agreements of the bank that has no words of its own.
pub(super) fn state(role: VifRole, words: Vec<((Region, u32), u32)>, log: &[Access]) -> Words {
    let of_the_mac = |offset: usize| {
        let mut all = words.iter();
        let found =
            all.find(|((region, at), _)| *region == wifi_mac::REGION && *at as usize == offset);
        found.map_or(0, |(_, word)| *word)
    };
    let mut state = Words::new();
    for ((region, offset), word) in &words {
        let mine = word & bits(role, *region, *offset as usize);
        if mine != 0 && holds(*region, *offset as usize, of_the_mac) {
            state.insert((region.name(), *offset), mine);
        }
    }
    if role == VifRole::AccessPoint {
        let entries = extra_agreements(log).into_iter();
        state.extend(entries.map(|(entry, control)| (("extra agreements", entry), control)));
    }
    state
}
