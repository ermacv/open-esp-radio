//! Stateless policy recovered from the ESP32-S31 net80211 TX classifier.
//!
//! Raw ESF, descriptor, and node layouts remain in the target adapter. This
//! module contains only finite decisions which can be verified on the host.

use oer_protocols_ieee802_wire::EtherType;
use oer_protocols_network_wire::ip::{DsField, Ipv6HeaderPrefix};

/// The classifier's protocol word: the EtherType octets as they lie in the
/// frame, read as a little-endian `u16`.
const fn protocol_word(ether_type: EtherType) -> u16 {
    u16::from_le_bytes(ether_type.octets())
}

pub const ETHER_TYPE_IPV4: u16 = protocol_word(EtherType::IPV4);
pub const ETHER_TYPE_ARP: u16 = protocol_word(EtherType::ARP);
pub const ETHER_TYPE_EAPOL: u16 = protocol_word(EtherType::EAPOL);
pub const ETHER_TYPE_WAPI: u16 = protocol_word(EtherType::WAPI);
pub const ETHER_TYPE_IPV6: u16 = protocol_word(EtherType::IPV6);
/// The vendor classifier's private priority marker.
pub const ETHER_TYPE_VENDOR_PRIORITY: u16 = 0xeeee;

/// How the vendor station sends an ARP frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArpRate {
    /// At the fixed per-packet rate.
    Fixed,
    /// At the rate policy's.
    Policy,
}

pub const fn uses_fixed_per_packet_rate(
    protocol: u16,
    arp: ArpRate,
    udp_ports: Option<(u16, u16)>,
) -> bool {
    if protocol == ETHER_TYPE_EAPOL || protocol == ETHER_TYPE_WAPI {
        return true;
    }
    if protocol == ETHER_TYPE_ARP {
        return matches!(arp, ArpRate::Fixed);
    }
    if protocol != ETHER_TYPE_IPV4 {
        return false;
    }
    match udp_ports {
        Some((source, destination)) => {
            source == 53 || source == 67 || source == 68 || destination == 53
        }
        None => false,
    }
}

pub const fn user_priority(protocol: u16, ipv4_tos: Option<u8>, ipv6_prefix: Option<u32>) -> u32 {
    match protocol {
        ETHER_TYPE_IPV4 => match ipv4_tos {
            Some(tos) => DsField::from_bytes([tos]).class_selector() as u32,
            None => 0,
        },
        ETHER_TYPE_IPV6 => match ipv6_prefix {
            Some(prefix) => {
                let first =
                    oer_portable_values_bounded::bits::U8::<8>::field_u32::<24>(prefix).get();
                let second =
                    oer_portable_values_bounded::bits::U8::<8>::field_u32::<16>(prefix).get();
                let header = Ipv6HeaderPrefix::from_bytes([first, second]);
                DsField::from_bytes([header.traffic_class()]).class_selector() as u32
            }
            None => 0,
        },
        ETHER_TYPE_VENDOR_PRIORITY => 5,
        _ => 0,
    }
}

/// Whether an access category requires admission control (the AP's ACM bit,
/// IEEE 802.11-2020 9.4.2.28).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    Free,
    Required,
}

/// The priority a frame of `priority` goes out at, given which of voice,
/// video and best effort require admission control.
pub const fn apply_wmm_admission(mut priority: u32, admission: [Admission; 3]) -> u32 {
    let mut access_category = match priority {
        0 | 3 => 2,
        1 | 2 => return priority,
        4 | 5 => 1,
        6 | 7 => 0,
        _ => return 7,
    };
    // Exact transition pairs reconstructed from pinned
    // libnet80211.a[ieee80211_output.o]. A transition always increases the
    // access-category index and category 3 is terminal.
    let [voice, video, best_effort] = admission;
    if access_category == 0 {
        if matches!(voice, Admission::Free) {
            return priority;
        }
        priority = 5;
        access_category = 1;
    }
    if access_category == 1 {
        if matches!(video, Admission::Free) {
            return priority;
        }
        priority = 0;
    }
    if matches!(best_effort, Admission::Free) {
        return priority;
    }
    1
}

#[cfg(test)]
mod tests;
