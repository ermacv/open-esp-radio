//! What the ring's last buffer is kept for.
//!
//! A management frame has it without a rule, a beacon among them, as long as a rule is on; there is one buffer, and the
//! first that comes has it. So a row here takes the place from a beacon, and earns it by what is lost with the frame: one
//! that nobody sends again, or that a link stands or falls by. The rows are for the station and the access point alike:
//! a rule for one of them ends the keeping for the other (`HW_WIFIMAC_LAST_RX_BUFFER_KEEPS_FOR_20261230`).
//!
//! A departure from the vendor's six by decision, which the pair `mac-start` states. Two of his are left out:
//!
//! - ICMP: the sender's MAC repeats a ping by itself, and one that came ahead of a beacon had the place.
//! - 08 08, Frame Relay ARP (IANA, IEEE 802 Numbers): no one sends it on a network of ours.

use oer_ip_espressif_wifi_mac_block::{LastBufferRule, LastBufferRules};

/// The octets of a type behind LLC and SNAP, and of the ports of an IPv4 packet without options behind them.
const TYPE: u8 = 6;
const PORTS: u8 = 8 + 20;

/// DHCP's ports, a server's and a client's. IETF RFC 2131, 4.1.
const SERVER: u8 = 67;
const CLIENT: u8 = 68;

/// SOURCE(esp32s31): HW_WIFIMAC_LAST_RX_BUFFER_FOUR_RULES_20261230, that these four together keep the buffer: some sets of
/// rules keep none, for a reason that is not known.
pub(crate) const LAST_BUFFER: LastBufferRules = LastBufferRules::new(&[
    // ARP: a request goes to all, and nobody repeats a frame to a group.
    LastBufferRule::in_body::<TYPE, 2>([0x08, 0x06]),
    // EAPOL: without it a link does not come up, or loses its keys.
    LastBufferRule::in_body::<TYPE, 2>([0x88, 0x8e]),
    // DHCP, a server's answer: it may go to all, and without it the station has no address.
    LastBufferRule::in_body::<PORTS, 4>([0, SERVER, 0, CLIENT]),
    // DHCP, a client's request: the same for a client of the access point.
    LastBufferRule::in_body::<PORTS, 4>([0, CLIENT, 0, SERVER]),
]);
