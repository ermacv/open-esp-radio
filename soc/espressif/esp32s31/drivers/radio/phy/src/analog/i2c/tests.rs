/// `phy_rc_cal`'s five codes of a result, written out from its formula:
/// at 0 (base 56), at 45 (base 101) and above 45, bounded to 50 (base 106).
#[test]
fn the_rc_calibration_derives_its_five_codes_from_the_vendor_s_formula() {
    for (result, codes) in [
        (0, [14, 3, 4, 3, 5]),
        (45, [33, 12, 14, 11, 16]),
        (46, [35, 13, 15, 12, 18]),
        (u8::MAX, [35, 13, 15, 12, 18]),
    ] {
        let rc = crate::analog::i2c::RcCalibration::of(result);
        assert_eq!(rc.result().get(), result);
        assert_eq!(rc.filter_dcap().codes(), codes, "{result}");
    }
}
