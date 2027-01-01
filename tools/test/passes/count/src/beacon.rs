//! What the other side reads in a beacon of ours: for whom it says that something waits.

use oer_protocols_ieee80211_wire::element::{ElementId, Elements};
use oer_protocols_ieee80211_wire::station_beacon::{Among, BufferedTraffic, Tim};

/// Whom a beacon names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Names {
    Nobody,
    /// The client at this place, from nought, and no other.
    Client(u8),
    /// The group, and no client.
    Everyone,
}

/// The octets before the elements: the header, the timestamp, the interval and the capabilities.
///
/// SOURCE: IEEE Std 802.11-2024, 9.3.3.2 and 9.3.3.3.
const FIXED: usize = 24 + 8 + 2 + 2;
/// The identifiers that an association may have, from one on.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.1.8.
const ASSOCIATIONS: u16 = 2_007;

/// Whom `frame`, a beacon, names: none where it names several, or is none that says it.
pub(crate) fn names(frame: &[u8]) -> Option<Names> {
    let mut elements = Elements::new(frame.get(FIXED..)?);
    let tim = elements.find(|element| element.id == ElementId::TIM)?;
    let tim = Tim::read(tim.body)?;
    let waits = |of: &u16| tim.says(*of, Among::Nobody) == BufferedTraffic::Buffered;
    let mut named = (1..=ASSOCIATIONS).filter(waits);
    match (named.next(), named.next(), tim.group()) {
        (None, _, BufferedTraffic::Clear) => Some(Names::Nobody),
        (None, _, BufferedTraffic::Buffered) => Some(Names::Everyone),
        (Some(one), None, BufferedTraffic::Clear) => {
            let client = u8::try_from(one.checked_sub(1)?).ok()?;
            Some(Names::Client(client))
        }
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::frames::BEACON;

    /// A beacon with this TIM between two other elements.
    pub(crate) fn beacon(tim: &[u8]) -> Vec<u8> {
        let mut frame = vec![0; FIXED];
        frame[0] = BEACON;
        frame.extend([0, 2, b'a', b'p', 5, u8::try_from(tim.len()).unwrap()]);
        frame.extend(tim);
        frame.extend([42, 1, 0]);
        frame
    }

    #[test]
    fn a_beacon_names_one_or_the_group_or_nobody() {
        for (tim, named) in [
            (&[0, 1, 0, 0][..], Some(Names::Nobody)),
            (&[0, 1, 0, 0b10], Some(Names::Client(0))),
            (&[0, 1, 0, 0, 0b1], Some(Names::Client(7))),
            (&[0, 1, 1, 0], Some(Names::Everyone)),
            (&[0, 1, 0, 0b110], None),
            (&[0, 1, 1, 0b10], None),
            // No DTIM's: what it says of the group is not for now.
            (&[1, 2, 1, 0], Some(Names::Nobody)),
        ] {
            assert_eq!(names(&beacon(tim)), named, "{tim:?}");
        }
        assert_eq!(names(&[0; 40]), None);
    }
}
