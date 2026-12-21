//! The one copy of the network's bytes into the port's buffer.

/// Lay an MPDU at the start of `room`, the port's buffer: its `front`, then
/// its `payload`. What lies past the MPDU stays as it was; octets past the
/// room are left out, and the caller's length says that there are none.
///
/// The payload goes as one slice into one slice, one loop with no choice of
/// a source in it; the front is a few octets made as they are written.
pub(crate) fn lay(room: &mut [u8], front: impl Iterator<Item = u8>, payload: &[u8]) {
    let mut places = room.iter_mut();
    // The front is asked before the place, so that its end takes none.
    for (octet, place) in front.zip(places.by_ref()) {
        *place = octet;
    }
    for (place, octet) in places.into_slice().iter_mut().zip(payload) {
        *place = *octet;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_mpdu_is_its_front_and_then_its_payload_and_nothing_past_it_changes() {
        let mut room = [0xee; 8];
        lay(&mut room, [1, 2, 3].into_iter(), &[4, 5]);
        assert_eq!(room, [1, 2, 3, 4, 5, 0xee, 0xee, 0xee]);
    }

    #[test]
    fn an_mpdu_as_long_as_its_room_fills_it() {
        let mut room = [0; 5];
        lay(&mut room, [1, 2, 3].into_iter(), &[4, 5]);
        assert_eq!(room, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn an_empty_payload_leaves_the_front_alone() {
        let mut room = [0xee; 4];
        lay(&mut room, [1, 2].into_iter(), &[]);
        assert_eq!(room, [1, 2, 0xee, 0xee]);
    }
}
