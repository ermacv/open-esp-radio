use super::calculate_rfpll_sdm;

#[test]
fn sdm_image_matches_the_actual_xtal_duty_request() {
    assert_eq!(
        calculate_rfpll_sdm(0x983, 0).bytes(),
        [0x05, 0xaa, 0x2a, 0x31]
    );
    // The 40 MHz crystal's divisor, with an offset above 4 GHz.
    assert_eq!(
        calculate_rfpll_sdm(0x0fa1, 7).bytes(),
        [0x04, 0x30, 0x46, 0x1b]
    );
}

#[test]
fn modeled_sdm_split_matches_the_old_packing() {
    for frequency in [0_u16, 2400, 2484, 4000, 4001, 5000, u16::MAX] {
        {
            for offset in [0_u8, 1, 127, u8::MAX] {
                let divisor = 40_u64;
                let scaled_offset = ((u32::from(offset).wrapping_shl(18) as i32) / 1_000) as u32;
                let scaled = u32::from(frequency)
                    .wrapping_shl(18)
                    .wrapping_add(scaled_offset);
                let (shift, first_divisor) = if frequency > 4_000 { (5, 27) } else { (3, 3) };
                let encoded = (((u64::from(scaled) << shift) / first_divisor / divisor) as u32)
                    .wrapping_add(0xff00_0000);
                let old = [
                    (encoded & 7) as u8,
                    (encoded >> 3) as u8,
                    (encoded >> 11) as u8,
                    (encoded >> 19) as u8,
                ];
                assert_eq!(calculate_rfpll_sdm(frequency, offset).bytes(), old);
            }
        }
    }
}

#[test]
fn modeled_capacitor_split_matches_the_old_packing() {
    for value in 0..=super::RfpllCapacitorCode::MAX {
        let code = super::RfpllCapacitorCode::new(value).expect("bounded code");
        assert_eq!(
            [code.low_byte(), code.high_bit()],
            [value as u8, (value >> 8) as u8]
        );
    }
}

/// The code a request programs at the edges: the vendor's own up to 511,
/// zero below zero as ROM `phy_write_pll_cap` clamps it, and above 511 the
/// low nine bits (the vendor also sets bit 7 of the byte; we do not).
#[test]
fn a_request_programs_the_vendor_s_code_to_511_and_nine_bits_above() {
    let programmed = |requested: u16| {
        let code = super::RfpllCapacitorCode::programmed(requested);
        u16::from_le_bytes([code.low_byte(), code.high_bit()])
    };
    for (requested, code) in [
        (0, 0),
        (1, 1),
        (0xff, 0xff),
        (0x100, 0x100),
        (0x1ff, 0x1ff),
        (0x200, 0),
        (0x201, 1),
        (0x2ff, 0xff),
        (0x3ff, 0x1ff),
        (0x7fff, 0x1ff),
        (0x8000, 0),
        (0xffff, 0),
        (0xffe3, 0),
    ] {
        assert_eq!(programmed(requested), code, "request {requested:#x}");
    }
}
