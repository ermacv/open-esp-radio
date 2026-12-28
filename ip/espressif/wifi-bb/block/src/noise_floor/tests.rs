use oer_portable_values_bounded::bits::U32;

use super::NoiseLevel;

/// The vendor's two roundings of each code, by division: down to a quarter, then to the nearest dBm.
#[test]
fn every_code_of_the_noise_floor_is_rounded_as_the_rom_and_the_blob_do() {
    let dbm = |code| NoiseLevel::of_code(U32::new(code).unwrap()).dbm();
    for code in 0..0x1000_u32 {
        let quarters = (i64::from(code) - 0x1000).div_euclid(4);
        let whole = (quarters + 2).div_euclid(4);
        assert_eq!(i64::from(dbm(code)), whole.max(-128), "{code:#x}");
    }
    // -96 and -92 dBm, and the last code below zero, which rounds to it.
    assert_eq!([0xa00, 0xa40, 0xfff].map(dbm), [-96, -92, 0]);
    // On both sides of a half, which goes up.
    assert_eq!([0xa57, 0xa58].map(dbm), [-91, -90]);
}
