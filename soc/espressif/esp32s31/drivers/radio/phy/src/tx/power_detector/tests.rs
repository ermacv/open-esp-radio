use super::*;

#[test]
fn pure_sar_translation_matches_rom_unsigned_rules() {
    assert_eq!(sar_signal_reference(100, [25, 75]), [100, 50]);
    assert_eq!(sar_signal_reference(0xffff, [0, -1]), [24, -1]);
    // Negative codes are compared as the ROM's unsigned halfwords.
    assert_eq!(sar_signal_reference(0, [-30, -20]), [0, 10]);
}
