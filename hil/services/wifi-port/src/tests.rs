//! The service's own arithmetic.

use super::*;

#[test]
fn each_frames_payload_is_its_own() {
    for number in [0, 1, 255, 256, u16::MAX] {
        let one = payload(number);
        assert_eq!(one[..2], number.to_le_bytes());
        assert_ne!(one, payload(number.wrapping_add(1)));
    }
}

#[test]
fn the_longest_answer_fits_one_frame() {
    let received = Received {
        from: [FromPeer {
            whole: u16::MAX,
            mismatched: u16::MAX,
            last: Some(u16::MAX),
        }; PEERS],
        group: FromPeer {
            whole: u16::MAX,
            mismatched: u16::MAX,
            last: Some(u16::MAX),
        },
        probe_requests: u16::MAX,
        lent: u16::MAX,
        copied: u16::MAX,
        earlier_key: u16::MAX,
        refused: u16::MAX,
        needs_stop: true,
    };
    let mut frame = [0; oer_protocols_hil_protocol::MAX_POSTCARD_BYTES];
    assert!(postcard::to_slice(&Taken::Taken(received), &mut frame).is_ok());
}
