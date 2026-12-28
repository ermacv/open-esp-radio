use super::{SynthesizerFrequency, calculate_rfpll_sdm};

fn sdm(mhz: u16) -> [u8; 4] {
    calculate_rfpll_sdm(SynthesizerFrequency::from_mhz(mhz)).bytes()
}

#[test]
fn sdm_image_matches_the_actual_xtal_duty_request() {
    assert_eq!(sdm(0x983), [0x05, 0xaa, 0x2a, 0x31]);
    // The 40 MHz crystal's divisor above 4 GHz.
    assert_eq!(sdm(0x0fa1), [0x05, 0x29, 0x46, 0x1b]);
}

#[test]
fn modeled_sdm_split_matches_the_old_packing() {
    for frequency in [0_u16, 2400, 2484, 4000, 4001, 5000, u16::MAX] {
        {
            {
                let divisor = 40_u64;
                let scaled = u32::from(frequency).wrapping_shl(18);
                let (shift, first_divisor) = if frequency > 4_000 { (5, 27) } else { (3, 3) };
                let quotient = (u64::from(scaled) << shift) / first_divisor / divisor;
                let encoded = u32::try_from(quotient & 0xffff_ffff)
                    .unwrap()
                    .wrapping_add(0xff00_0000);
                let byte = |word: u32| u8::try_from(word & 0xff).unwrap();
                let old = [
                    byte(encoded & 7),
                    byte(encoded >> 3),
                    byte(encoded >> 11),
                    byte(encoded >> 19),
                ];
                assert_eq!(sdm(frequency), old);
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
            [
                u8::try_from(value & 0xff).unwrap(),
                u8::try_from(value >> 8).unwrap()
            ]
        );
    }
}

/// The code a request programs at the edges: the vendor's own up to 511,
/// zero below zero as ROM `phy_write_pll_cap` clamps it, and above 511 the
/// low nine bits (the vendor also sets bit 7 of the byte; we do not).
#[test]
fn a_request_programs_the_vendor_s_code_to_511_and_nine_bits_above() {
    let programmed = |requested: u16| {
        let code = super::RfpllCapacitorCode::programmed(super::CapacitorRequest::of(requested));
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
