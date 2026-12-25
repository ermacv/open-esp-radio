//! The service's own arithmetic.

use super::*;

#[test]
fn each_frames_body_is_its_own() {
    for number in [0, 1, 255, 256, u16::MAX] {
        let one = body(number);
        assert_eq!(one[8..10], number.to_le_bytes());
        assert_ne!(one, body(number.wrapping_add(1)));
    }
}
