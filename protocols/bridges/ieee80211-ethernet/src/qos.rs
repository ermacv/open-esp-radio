//! Which user priority a packet has: its DSCP through the station-safe mapping of RFC 8325.
//!
//! The mapping is a policy, not an authorization: an application's marking can request Voice (EF,
//! VOICE-ADMIT). The engine decides the final priority from the link and its admission control.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_core_datapath::network;
use oer_protocols_ieee80211_wire::qos::WmmUserPriority;
use oer_protocols_network_contracts_ethernet::{Priorities, Priority};
use oer_protocols_network_wire::ip::Dscp;

/// RFC 8325 station-safe DSCP mapping.
///
/// Only the standardized service-class codepoints receive elevated
/// priority. Unknown codepoints and endpoint-sourced CS6/CS7 are bleached
/// to UP0, so a marking does not acquire the network-control priority.
/// RFC 8622's Lower Effort codepoint joins CS1 in the background category.
pub const fn station_user_priority(dscp: Dscp) -> WmmUserPriority {
    match dscp.value() {
        // Lower Effort and CS1.
        1 | 8 => WmmUserPriority::UP1,
        // AF2x low-latency data.
        18 | 20 | 22 => WmmUserPriority::UP3,
        // AF3x, CS3, AF4x and CS4 video classes.
        24 | 26 | 28 | 30 | 32 | 34 | 36 | 38 => WmmUserPriority::UP4,
        // CS5 signaling.
        40 => WmmUserPriority::UP5,
        // VOICE-ADMIT and EF telephony.
        44 | 46 => WmmUserPriority::UP6,
        // DF, OAM, AF1x, CS6/CS7 and unassigned values fail closed to BE.
        _ => WmmUserPriority::UP0,
    }
}

/// A user priority in the network's words: IEEE Std 802.11-2024, 10.2.3.2, takes the eight of
/// IEEE Std 802.1Q as they are.
pub(crate) const fn priority(of: WmmUserPriority) -> Priority {
    Priority::new(U8::field::<0>(of.value()))
}

/// The engine's set in the network's words.
pub(crate) fn priorities(of: network::Priorities) -> Priorities {
    of.each()
        .fold(Priorities::NONE, |set, one| set.with(priority(one)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn station_dscp_mapping_bleaches_unassigned_and_network_control_values() {
        let cases = [
            (0, 0),
            (1, 1),
            (8, 1),
            (10, 0),
            (18, 3),
            (24, 4),
            (34, 4),
            (40, 5),
            (44, 6),
            (46, 6),
            (48, 0),
            (56, 0),
            (63, 0),
        ];
        for (dscp, priority) in cases {
            assert_eq!(
                station_user_priority(Dscp::new(dscp).unwrap()).value(),
                priority
            );
        }
    }
}
