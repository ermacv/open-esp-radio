//! What a room says of the frame written in it.

extern crate std;

use super::Slot;

#[test]
fn a_frame_longer_than_its_room_was_not_written_there() {
    let mut bytes = [0; 16];
    let slot = Slot::new(&mut bytes);
    assert_eq!(slot.filled(16).map(|frame| frame.octets()), Some(16));
    assert_eq!(slot.filled(17), None);
}
