//! The one copy of the network's bytes into the port's buffer.

use oer_protocols_ieee802_wire::ethernet::HEADER_LEN as ETHERNET_HEADER_LEN;
use oer_protocols_ieee80211_contracts_lower_mac::FrameRoom;

/// Write the Ethernet frame `frame` in `room`, its payload where the front ends: its
/// header lies at the end of the front's octets, which are written over it as the
/// frame is laid. What lies past the frame stays as it was; octets past the
/// room are left out, and the caller's length says that there are none.
pub(crate) fn fill(room: &mut impl FrameRoom, frame: &[u8]) {
    // A front is longer than an Ethernet header: LLC/SNAP and a MAC header.
    let at = room.front().get().saturating_sub(ETHERNET_HEADER_LEN);
    let mut octets = room.octets().iter_mut();
    for _ in octets.by_ref().take(at) {}
    oer_portable_values_bounded::copy(octets.into_slice(), frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_contracts_lower_mac::FrontLength;

    struct Room([u8; 40]);

    impl FrameRoom for Room {
        fn front(&self) -> FrontLength {
            FrontLength::constant::<20>()
        }

        fn octets(&mut self) -> &mut [u8] {
            &mut self.0
        }
    }

    #[test]
    fn a_payload_begins_where_the_front_ends_and_nothing_past_it_changes() {
        let mut room = Room([0xee; 40]);
        let mut frame = [1; ETHERNET_HEADER_LEN + 3];
        frame[ETHERNET_HEADER_LEN..].copy_from_slice(&[7, 8, 9]);
        fill(&mut room, &frame);
        assert_eq!(room.0[..6], [0xee; 6]);
        assert_eq!(room.0[6..20], [1; 14]);
        assert_eq!(room.0[20..23], [7, 8, 9]);
        assert_eq!(room.0[23..], [0xee; 17]);
    }

    #[test]
    fn a_frame_past_the_room_is_cut_at_its_end() {
        let mut room = Room([0; 40]);
        fill(&mut room, &[5; 60]);
        assert_eq!(room.0[..6], [0; 6]);
        assert_eq!(room.0[6..], [5; 34]);
    }
}
