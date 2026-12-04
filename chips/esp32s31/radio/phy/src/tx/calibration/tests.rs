use super::*;

#[test]
fn power_db_uses_explicit_reference_codes() {
    assert_eq!(phy_tx_power_db(100, [90, 110], 4), 40);
}

#[test]
fn the_back_off_by_20_from_19_wraps_to_the_byte_0xff_and_from_20_reaches_0() {
    // SOURCE: rev0 ROM `phy_get_power_atten`: the back-off is a 16-bit
    // subtraction and the tone takes its low byte.
    assert_eq!(super::attenuation_byte(19_i16.wrapping_sub(20)), 0xff);
    assert_eq!(super::attenuation_byte(20_i16.wrapping_sub(20)), 0);
    assert_eq!(super::attenuation_byte(120), 120);
}
