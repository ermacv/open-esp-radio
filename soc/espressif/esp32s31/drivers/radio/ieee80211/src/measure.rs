//! MEASURE, 763/H3: what the MAC is told of a set of BSSIDs, and what its hardware passes of one board.
use crate::{client::OpenMac, places::MacPlaces};
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering::SeqCst};
use oer_ip_espressif_wifi_mac_block::{
    MacBssidSet, MacHeBssColor,
    registers::multi_bssid_control::{BssColorEnable, PartialBssColorEnable},
};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::RxHead;
use oer_protocols_ieee80211_wire::frame::ManagementSubtype;

// Bit 0: the set. Bit 1: HE.
oer_soc_espressif_family_platform_runtime::placed_static! {
    pub static TELL: AtomicU8 = AtomicU8::new(0), in critical_data "measure_tell";
}
// The last octet of the transmitting BSSID, and the index.
oer_soc_espressif_family_platform_runtime::placed_static! {
    pub static TRANSMITTING: AtomicU8 = AtomicU8::new(0), in critical_data "measure_transmitting";
}
oer_soc_espressif_family_platform_runtime::placed_static! {
    pub static INDEX: AtomicU8 = AtomicU8::new(0), in critical_data "measure_index";
}
// Whose frames are counted, by the last four octets.
oer_soc_espressif_family_platform_runtime::placed_static! {
    pub static WATCHED: AtomicU32 = AtomicU32::new(0), in critical_data "measure_watched";
}
// Beacons of it, its frames to the group, those to us, its others, and everybody else's.
oer_soc_espressif_family_platform_runtime::placed_static! {
    pub static PASSED: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5], in critical_data "measure_passed";
}

pub(crate) fn tell<M: MacPlaces>(mac: &mut OpenMac<M>) {
    let tell = TELL.load(SeqCst);
    mac.mac_mut().clear_he_association();
    if tell & 2 != 0 {
        mac.mac_mut().connect_he_bss(
            MacHeBssColor::from_bits(U32::field::<0>(37)),
            BssColorEnable::Enabled,
            PartialBssColorEnable::Disabled,
        );
    }
    if tell & 1 != 0
        && let Some(set) = MacBssidSet::new(
            Index::constant::<0>(),
            INDEX.load(SeqCst),
            TRANSMITTING.load(SeqCst),
        )
    {
        mac.mac_mut().join_bssid_set(set);
    }
}

pub(crate) fn passed(head: &RxHead, own: Eui48) {
    let RxHead::Frame(header) = head else { return };
    let [_, _, a, b, c, d] = header.transmitter.octets();
    let at = if u32::from_le_bytes([a, b, c, d]) != WATCHED.load(SeqCst) {
        4
    } else if header.control.is_management_frame()
        && header.control.management_subtype() == ManagementSubtype::Beacon
    {
        0
    } else if header.receiver == own {
        2
    } else if header.control.carries_msdu() {
        1
    } else {
        3
    };
    PASSED[at].fetch_add(1, SeqCst);
}
