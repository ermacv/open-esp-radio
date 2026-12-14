use super::*;

#[test]
fn temperature_to_power_matches_all_signed_16_bit_deltas() {
    for raw_delta in 0..=u16::MAX {
        let delta = raw_delta as i16;
        assert_eq!(
            temperature_to_tracking_power(0, 0_i16.wrapping_sub(delta)),
            if delta > 0 {
                (delta / 8) as i8
            } else {
                ((i32::from(delta) / 3) as u8) as i8
            },
        );
    }
}
