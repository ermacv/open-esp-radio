//! Stateless policy recovered from the ESP32-S31 net80211 TX classifier.
//!
//! Raw ESF, descriptor, and node layouts remain in the target adapter. This
//! module contains only finite decisions which can be verified on the host.

use oer_portable_values_bounded::{Index, bits::U32};
use oer_protocols_ieee802_wire::EtherType;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_network_wire::ip::{DsField, Ipv6HeaderPrefix};

/// The vendor classifier's private priority marker: the same octets in either
/// order, as the classifier reads its protocol word little-endian.
pub const VENDOR_PRIORITY: EtherType = EtherType::new(0xeeee);

/// How the vendor station sends an ARP frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArpRate {
    /// At the fixed per-packet rate.
    Fixed,
    /// At the rate policy's.
    Policy,
}

pub const fn uses_fixed_per_packet_rate(
    protocol: EtherType,
    arp: ArpRate,
    udp_ports: Option<(u16, u16)>,
) -> bool {
    match protocol {
        EtherType::EAPOL | EtherType::WAPI => return true,
        EtherType::ARP => return matches!(arp, ArpRate::Fixed),
        EtherType::IPV4 => {}
        _ => return false,
    }
    match udp_ports {
        Some((source, destination)) => {
            source == 53 || source == 67 || source == 68 || destination == 53
        }
        None => false,
    }
}

/// The user priority of a frame of `protocol`: the class selector of its
/// packet's differentiated services, where it has one.
pub fn user_priority(
    protocol: EtherType,
    ipv4: Option<DsField>,
    ipv6: Option<Ipv6HeaderPrefix>,
) -> WmmUserPriority {
    let of = |services: DsField| {
        Index::of_number(U32::<3>::field::<0>(u32::from(services.class_selector())))
            .read(&WmmUserPriority::ALL)
    };
    match protocol {
        EtherType::IPV4 => ipv4.map_or(WmmUserPriority::UP0, of),
        EtherType::IPV6 => ipv6.map_or(WmmUserPriority::UP0, |header| {
            of(DsField::from_bytes([header.traffic_class()]))
        }),
        VENDOR_PRIORITY => WmmUserPriority::UP5,
        _ => WmmUserPriority::UP0,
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
///
/// The transitions of pinned `libnet80211.a[ieee80211_output.o]`: from voice to
/// video, from video to best effort, from there to background, which is the
/// last.
pub const fn apply_wmm_admission(
    priority: WmmUserPriority,
    [voice, video, best_effort]: [Admission; 3],
) -> WmmUserPriority {
    let mut priority = priority;
    if matches!(priority, WmmUserPriority::UP6 | WmmUserPriority::UP7) {
        if matches!(voice, Admission::Free) {
            return priority;
        }
        priority = WmmUserPriority::UP5;
    }
    if matches!(priority, WmmUserPriority::UP4 | WmmUserPriority::UP5) {
        if matches!(video, Admission::Free) {
            return priority;
        }
        priority = WmmUserPriority::UP0;
    }
    if matches!(priority, WmmUserPriority::UP0 | WmmUserPriority::UP3)
        && matches!(best_effort, Admission::Required)
    {
        return WmmUserPriority::UP1;
    }
    priority
}

#[cfg(test)]
mod tests;
