//! Which entry of the MAC's key table each key of the port lies in.
//!
//! The one map, for the write of a key and for the start of a chain that it seals: by whose
//! key it is, its kind and its place, and never by the Key ID, which an entry holds as a field.
//! The vendor computes the entry of the Key ID, so that his station's group key of Key ID 3,
//! which an access point may send, lands in the entry of its pairwise key.
//!
//! | Whose key | Place | Entry |
//! |---|---|---|
//! | the station's, group | 0; 1 | 0; 1 |
//! | the access point's, group | 0; 1 | 2; 3 |
//! | the station's, pairwise | 0 | 4 |
//! | the access point's, of a client | its place | 8 and on |
//!
//! SOURCE(esp32s31): the vendor's numbers for the two Key IDs a renewal goes between, from
//! `esp32-wifi-lib@5ac14987`: `libnet80211[ieee80211_supplicant.o]`'s
//! `esp_wifi_get_sta_hw_key_idx_internal` (4 for a pairwise key; 0 and 1 for a group key of
//! Key ID 1 and 2), its `esp_wifi_set_ap_key_internal` +0x20..+0x26 (the Key ID and one), and
//! `libnet80211[wl_cnx.o]::cnx_node_alloc` +0xaa..+0xb8 (a client's number from one, and 7).

use oer_ip_espressif_wifi_mac_block::{MacKeyEntryIndex, registers::entry_peer_control};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ChainKey, InterfaceCounts, Layout, LayoutCounts, VifRole,
};

/// The entries from `FIRST` on, as many as the constant has. One past the table's does not
/// build.
const fn entries<const FIRST: usize, const COUNT: usize>() -> [MacKeyEntryIndex; COUNT] {
    const {
        if FIRST + COUNT > entry_peer_control::COUNT {
            panic!("the key table has the entries");
        }
    }
    let mut entries = [MacKeyEntryIndex::clamped(FIRST); COUNT];
    let mut rest: &mut [MacKeyEntryIndex] = &mut entries;
    let mut next = FIRST;
    while let [entry, after @ ..] = rest {
        // Below the table's count as it is.
        *entry = MacKeyEntryIndex::clamped(next);
        next = next.saturating_add(1);
        rest = after;
    }
    entries
}

// Two group keys of one Key ID, a station's and an access point's, are not taken for each other,
// whichever of the two pairs lies lower and whichever key is written first.
//
// SOURCE(esp32s31): HW_WIFIMAC_ONE_KEY_ID_IN_BOTH_ROLES_20261225.
const STATION_GROUP: [MacKeyEntryIndex; 2] = entries::<0, _>();
const ACCESS_POINT_GROUP: [MacKeyEntryIndex; 2] = entries::<2, _>();
const STATION_PAIRWISE: [MacKeyEntryIndex; 1] = entries::<4, _>();
/// Of the widest access point: fifteen clients.
const CLIENTS: [MacKeyEntryIndex; 15] = entries::<8, _>();

/// The receive agreements one of the MAC's two banks holds. A radio of both interfaces has a
/// bank for each. A station has all eight of the ordinary one, where the vendor gives it four.
///
/// SOURCE(esp32s31): each of the eight serves a station, alone and beside the seven others
/// (`HW_WIFIMAC_RX_AGREEMENTS_IN_EIGHT_ENTRIES_20261225`).
pub(crate) const BANK: usize =
    oer_ip_espressif_wifi_mac_block::registers::rx_block_ack_entry_control::COUNT;

/// The entry of the key at `key` of the interface of `role`.
pub fn entry(role: VifRole, key: ChainKey) -> MacKeyEntryIndex {
    match (role, key) {
        (VifRole::Station, ChainKey::Pairwise(at)) => at.of().read(&STATION_PAIRWISE),
        (VifRole::Station, ChainKey::Group(at)) => at.of().read(&STATION_GROUP),
        (VifRole::AccessPoint, ChainKey::Pairwise(at)) => at.of().read(&CLIENTS),
        (VifRole::AccessPoint, ChainKey::Group(at)) => at.of().read(&ACCESS_POINT_GROUP),
    }
}

/// Whether each place of the interface of `role` that `counts` counts has an entry of its own,
/// and its agreements a bank.
const fn holds(role: VifRole, counts: Option<InterfaceCounts>) -> bool {
    let Some(counts) = counts else {
        return true;
    };
    let (pairwise, groups) = match role {
        VifRole::Station => (STATION_PAIRWISE.len(), STATION_GROUP.len()),
        VifRole::AccessPoint => (CLIENTS.len(), ACCESS_POINT_GROUP.len()),
    };
    counts.pairwise <= pairwise && counts.groups <= groups && counts.agreements <= BANK
}

/// Whether the key table and the receive agreements' banks hold a layout of `counts`.
const fn held(counts: LayoutCounts) -> bool {
    holds(VifRole::Station, counts.station) && holds(VifRole::AccessPoint, counts.access_point)
}

/// The layout `L` is one the MAC's tables hold: a port of another does not build.
pub const fn serves<L: Layout>() {
    const {
        if !held(L::COUNTS) {
            panic!("every key place has an entry of the MAC's, and every agreement a bank's");
        }
    }
}

#[cfg(test)]
mod tests;
