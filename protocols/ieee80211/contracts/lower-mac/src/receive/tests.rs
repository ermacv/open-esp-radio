use super::*;

#[test]
fn a_header_is_the_frame_s_fields_and_the_offset_of_its_body() {
    let mut frame = [0; 30];
    frame[..2].copy_from_slice(&[0x88, 0x02]);
    for (at, octet) in [(4, 2), (10, 4), (16, 6)] {
        frame[at..at + 6].fill(octet);
    }
    frame[22..24].copy_from_slice(&[0x34, 0x12]);
    frame[24] = 5;
    let decoded = DecodedHeader::decode(&frame).unwrap();
    let header = RxHeader::of(&decoded, &frame).unwrap();
    assert_eq!(header.receiver, Eui48::new([2; 6]));
    assert_eq!(header.transmitter, Eui48::new([4; 6]));
    assert_eq!(header.address3, Eui48::new([6; 6]));
    assert_eq!(header.sequence_control.to_bytes(), [0x34, 0x12]);
    assert_eq!(header.qos.map(|qos| qos.to_bytes()), Some([5, 0]));
    assert_eq!(header.body, 26);
    // A frame shorter than the body the header was read with.
    assert_eq!(RxHeader::of(&decoded, &frame[..3]), None);
}

/// Every place there is has room, in the order they came; one that is among
/// them already stays where it is.
#[test]
fn a_service_lists_every_place_once() {
    let mut staged = StagedPlaces::EMPTY;
    assert!(staged.is_empty());
    let mut order: std::vec::Vec<_> = Index::<PLACES>::every().rev().collect();
    for place in &order {
        staged.push(*place);
    }
    staged.push(Index::FIRST);
    staged.push(order.remove(7));
    let places = Index::<PLACES>::every().rev();
    assert_eq!(staged.len(), PLACES);
    assert!(
        (0..=u8::MAX)
            .map_while(|before| staged.at(before))
            .eq(places)
    );
}

/// The lowest place that a set has not, up to the last one, and none of a set of all.
#[test]
fn the_first_place_out_of_a_set() {
    let mut set = PlaceSet::EMPTY;
    for place in Index::<PLACES>::every() {
        assert_eq!(set.first_out(), Some(place));
        set = set.with(place);
    }
    assert_eq!(set.first_out(), None);
    assert_eq!(set.without(Index::FIRST).first_out(), Some(Index::FIRST));
}

/// A frame that is neither leaves the record as it was: its reader refuses the unit by the answer.
#[test]
fn a_head_that_is_not_read_says_what_it_said() {
    let request = [0x84, 0];
    let mut head = RxHead::of(&request).unwrap();
    let before = head;
    for frame in [&[][..], &[0x84], &[0x08, 0x02, 0, 0], &[0x85, 0]] {
        assert_eq!(head.read(frame), None);
        assert_eq!(head, before);
    }
    let mut data = [0; 30];
    data[..2].copy_from_slice(&[0x08, 0x02]);
    assert_eq!(head.read(&data), Some(()));
    assert_eq!(head.header().map(|header| header.body), Some(24));
}
