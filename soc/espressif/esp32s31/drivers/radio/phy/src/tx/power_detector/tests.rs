use super::*;

#[test]
fn pure_sar_translation_matches_rom_unsigned_rules() {
    let above = |sample, codes| {
        let found = ReferenceCodes::halfwords(codes).signal_reference(SarCode::new(sample));
        [found.signal.get(), found.reference.get()]
    };
    assert_eq!(above(100, [25, 75]), [100, 50]);
    assert_eq!(above(0xffff, [0, -1]), [24, -1]);
    // Negative codes are compared as the ROM's unsigned halfwords.
    assert_eq!(above(0, [-30, -20]), [0, 10]);
}
