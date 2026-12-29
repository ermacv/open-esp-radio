use super::IqCorrection;

/// ROM `phy_get_iq_value`: the gain a six-bit signed field at bit 7, the phase a seven-bit one at
/// bit 0.
fn decoded(word: u16) -> (i32, i32) {
    let signed = |value: u16, width: u32| {
        let value = i32::from(value);
        if value >= 1 << (width - 1) {
            value - (1 << width)
        } else {
            value
        }
    };
    (signed(word >> 7 & 0x3f, 6), signed(word & 0x7f, 7))
}

/// Every pair of the bounds: the vendor's word of the receive calibration, the gain's byte over the
/// phase's converted as `phy_rxiq_cal_init` converts it, is the transmit calibration's; and the
/// ROM's decoder gives the pair back.
#[test]
fn the_two_calibrations_have_one_word_and_it_gives_the_correction_back() {
    let mut pairs = 0;
    for gain in -31..=31_i8 {
        for phase in -63..=63_i8 {
            let word = IqCorrection::new(gain, phase).word();
            let raw = u16::from(gain.cast_unsigned()) << 8 | u16::from(phase.cast_unsigned());
            assert_eq!(raw >> 1 & 0x1f80 | raw & 0x007f, word, "{gain} {phase}");
            assert_eq!(decoded(word), (gain.into(), phase.into()));
            pairs += 1;
        }
    }
    assert_eq!(pairs, 8_001);
}

#[test]
fn a_correction_is_held_to_its_bounds_and_none_is_the_word_zero() {
    for (given, held) in [
        ((32, 64), (31, 63)),
        ((-32, -64), (-31, -63)),
        ((i8::MIN, i8::MAX), (-31, 63)),
        ((31, -63), (31, -63)),
    ] {
        let correction = IqCorrection::new(given.0, given.1);
        assert_eq!((correction.gain(), correction.phase()), held, "{given:?}");
    }
    assert_eq!(IqCorrection::NONE.word(), 0);
}
