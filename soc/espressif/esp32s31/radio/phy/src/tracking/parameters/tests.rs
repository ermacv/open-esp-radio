use super::*;

#[test]
fn temperature_to_power_matches_all_signed_16_bit_deltas() {
    for delta in i16::MIN..=i16::MAX {
        assert_eq!(
            temperature_to_tracking_power(0, 0_i16.wrapping_sub(delta)),
            // The vendor's byte store of the quotient.
            i8::from_le_bytes([if delta > 0 {
                (delta / 8).to_le_bytes()[0]
            } else {
                (i32::from(delta) / 3).to_le_bytes()[0]
            }]),
        );
    }
}
