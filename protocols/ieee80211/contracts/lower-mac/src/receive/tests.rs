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
