use super::{ReceiverMhz, nrx_frequency_quotient, rv32_signed_div};

#[test]
fn nrx_division_matches_the_complete_rv32_input_domain() {
    assert_eq!(rv32_signed_div(80, 0), -1);
    assert_eq!(rv32_signed_div(i32::MIN, -1), i32::MIN);
    assert_eq!(rv32_signed_div(-1_610_612_736, 7), -230_087_533);

    assert_eq!(nrx_frequency_quotient(0, ReceiverMhz::new(0)), 0xffff_ffff);
    // The whole quotient; the field keeps its low 24 bits, 0x49_2493.
    assert_eq!(
        nrx_frequency_quotient(0x19, ReceiverMhz::new(7)),
        0xf249_2493
    );
    // The shift is the RV32 `sll`'s: its low five bits, so 0x20 shifts by
    // nothing and 0x21 by one.
    assert_eq!(nrx_frequency_quotient(0x20, ReceiverMhz::new(7)), 11);
    assert_eq!(nrx_frequency_quotient(0x21, ReceiverMhz::new(7)), 22);
}
