use super::*;

#[test]
fn power_db_uses_explicit_reference_codes_and_the_offset_360() {
    // 36 from the codes, plus the offset `phy_param[14..15]`.
    assert_eq!(
        phy_tx_power_db(SarCode::new(100), ReferenceCodes::halfwords([90, 110])),
        SixteenthDb::new(396)
    );
}

#[test]
fn the_back_off_by_20_from_19_amplifies_by_a_quarter_and_from_20_reaches_0() {
    let backed = |from: i16| ToneAttenuation::searched(from.wrapping_sub(20));
    assert_eq!(backed(19), ToneAttenuation::from_quarters(-1));
    assert_eq!(
        backed(19).quarters().cast_unsigned(),
        0xff,
        "the byte that the tone is given"
    );
    assert_eq!(backed(20), ToneAttenuation::ZERO);
    assert_eq!(ToneAttenuation::searched(120), ToneAttenuation::MOST);
}

/// A calibration's step up or down stops at zero and at the most, from below zero too.
#[test]
fn a_step_of_the_attenuation_stays_within_0_and_120() {
    let step = ToneAttenuation::from_quarters(0x18);
    for (from, raised, lowered) in [
        (-20, 4, 0),
        (0, 24, 0),
        (24, 48, 0),
        (100, 120, 76),
        (120, 120, 96),
    ] {
        let from = ToneAttenuation::from_quarters(from);
        assert_eq!(from.raised(step).quarters(), raised, "{from:?}");
        assert_eq!(from.lowered(step).quarters(), lowered, "{from:?}");
    }
}
