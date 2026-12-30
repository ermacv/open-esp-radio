use super::{U8, U16, U32, U64, Usize, ValueError};
use crate::Index;

const WORDS: [u32; 6] = [
    0,
    u32::MAX,
    0xdead_beef,
    0x8000_0001,
    0x1234_5678,
    0x5555_aaaa,
];

/// The literal forms a register accessor wrote before the cut had its own
/// definition: the getter `(word >> START) & mask`, the setter
/// `(word & !(mask << START)) | (value << START)`.
fn literal_get(word: u32, start: u32, width: u32) -> u32 {
    let mask = u32::MAX.wrapping_shr(32_u32.wrapping_sub(width));
    word.wrapping_shr(start) & mask
}

fn literal_set(word: u32, start: u32, width: u32, value: u32) -> u32 {
    let mask = u32::MAX.wrapping_shr(32_u32.wrapping_sub(width));
    (word & !mask.wrapping_shl(start)) | value.wrapping_shl(start)
}

fn check_at<const WIDTH: u32, const START: u32>() {
    for word in WORDS {
        let got = U32::<WIDTH>::field::<START>(word);
        assert_eq!(
            got.get(),
            literal_get(word, START, WIDTH),
            "{word:#x} {START} {WIDTH}"
        );
        for value in [
            0,
            U32::<WIDTH>::MAX,
            U32::<WIDTH>::MAX.wrapping_shr(1),
            1 & U32::<WIDTH>::MAX,
        ] {
            let number = U32::<WIDTH>::new(value).unwrap();
            assert_eq!(
                number.place::<START>(word),
                literal_set(word, START, WIDTH, value),
                "{word:#x} {START} {WIDTH} {value:#x}"
            );
        }
    }
}

#[test]
#[rustfmt::skip]
fn field_and_place_equal_the_literal_forms_at_every_start_and_width() {
    macro_rules! starts {
        ($width:literal; $($start:literal)*) => {$( check_at::<$width, $start>(); )*};
    }
    macro_rules! widths {
        ($($width:literal: $($start:literal)*;)*) => {$( starts!($width; $($start)*); )*};
    }
    // Every width with every start at which its field lies in the word.
    widths! {
        1: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31;
        2: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30;
        3: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29;
        4: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28;
        5: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27;
        6: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26;
        7: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25;
        8: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24;
        9: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23;
        10: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22;
        11: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21;
        12: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20;
        13: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19;
        14: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18;
        15: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17;
        16: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16;
        17: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15;
        18: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14;
        19: 0 1 2 3 4 5 6 7 8 9 10 11 12 13;
        20: 0 1 2 3 4 5 6 7 8 9 10 11 12;
        21: 0 1 2 3 4 5 6 7 8 9 10 11;
        22: 0 1 2 3 4 5 6 7 8 9 10;
        23: 0 1 2 3 4 5 6 7 8 9;
        24: 0 1 2 3 4 5 6 7 8;
        25: 0 1 2 3 4 5 6 7;
        26: 0 1 2 3 4 5 6;
        27: 0 1 2 3 4 5;
        28: 0 1 2 3 4;
        29: 0 1 2 3;
        30: 0 1 2;
        31: 0 1;
        32: 0;
    }
}

#[test]
fn a_number_admits_its_width_and_refuses_the_next_value() {
    assert_eq!(U8::<4>::new(15).map(U8::get), Ok(15));
    assert_eq!(
        U8::<4>::new(16),
        Err(ValueError {
            value: 16,
            width: 4
        })
    );
    assert_eq!(
        U16::<12>::new(4096),
        Err(ValueError {
            value: 4096,
            width: 12
        })
    );
    assert_eq!(U32::<32>::MAX, u32::MAX);
    assert_eq!(U64::<33>::MAX, (1 << 33) - 1);
    assert_eq!(U8::<3>::constant::<5>().get(), 5);
    assert_eq!(U16::<9>::ZERO.get(), 0);
    assert_eq!(U8::<4>::default(), U8::<4>::ZERO);
}

#[test]
fn widening_and_splitting_keep_every_bit() {
    assert_eq!(U16::<4>::constant::<9>().widen::<12>().get(), 9);
    let (low, high) = U32::<10>::constant::<0b10_1100_1101>().split::<4, 6>();
    assert_eq!((low.get(), high.get()), (0b1101, 0b10_1100));
    assert_eq!(U64::<32>::constant::<0xffff_fffe>().to_u32(), 0xffff_fffe);
    assert_eq!(u8::from(U8::<5>::constant::<17>()), 17);
}

#[test]
fn the_raw_widths_cut_and_place_like_the_word() {
    assert_eq!(U8::<3>::field::<5>(0b1010_0000).get(), 0b101);
    assert_eq!(
        U8::<3>::constant::<0b011>().place::<5>(0b1111_1111),
        0b0111_1111
    );
    assert_eq!(U64::<8>::field::<56>(0xab00_0000_0000_0000).get(), 0xab);
    assert_eq!(U16::<16>::constant::<0xbeef>().place::<0>(0), 0xbeef);
}

#[test]
fn the_word_number_takes_what_loses_nothing() {
    assert_eq!(U32::<8>::from(0xa5_u8).get(), 0xa5);
    assert_eq!(U32::<16>::from(0xbeef_u16).get(), 0xbeef);
    let index = crate::Index::<4>::new(3).unwrap();
    assert_eq!(U32::<2>::from(index).get(), 3);
    assert_eq!(U32::<12>::affine::<16, 8, 4>(index).get(), 56);
    assert_eq!(U32::<16>::from_le_bytes([0x34, 0x12]).get(), 0x1234);
}

// The cases the PAC held for its own number before it took this one.
#[test]
fn a_word_value_wider_than_its_field_is_an_error() {
    assert_eq!(U32::<7>::new(0x7f).map(U32::get), Ok(0x7f));
    assert_eq!(
        U32::<7>::new(0x80),
        Err(ValueError {
            value: 0x80,
            width: 7
        })
    );
    assert_eq!(U32::<32>::new(u32::MAX).map(U32::get), Ok(u32::MAX));
}

#[test]
fn a_byte_a_halfword_and_an_index_convert_into_a_field_that_holds_them() {
    assert_eq!(U32::<8>::from(0xff_u8).get(), 0xff);
    assert_eq!(U32::<10>::from(0x80_u8).get(), 0x80);
    assert_eq!(U32::<32>::from(7_u8).get(), 7);
    assert_eq!(U32::<16>::from(0xffff_u16).get(), 0xffff);
    assert_eq!(U32::<26>::from(0x1234_u16).get(), 0x1234);
    // An array of 128 elements fills seven bits; one of four, two.
    assert_eq!(U32::<7>::from(Index::<128>::constant::<127>()).get(), 127);
    assert_eq!(U32::<7>::from(Index::<120>::constant::<119>()).get(), 119);
    assert_eq!(U32::<2>::from(Index::<4>::constant::<3>()).get(), 3);
    assert_eq!(U32::<32>::from(Index::<4>::constant::<0>()).get(), 0);
}

#[test]
fn affine_values_are_the_constant_times_the_number_plus_the_constant() {
    assert_eq!(
        U32::<8>::affine::<1, 0xf5, 11>(Index::constant::<0>()).get(),
        0xf5
    );
    assert_eq!(
        U32::<8>::affine::<1, 0xf5, 11>(Index::constant::<10>()).get(),
        0xff
    );
    assert_eq!(
        U32::<9>::affine::<32, 31, 16>(Index::constant::<0>()).get(),
        31
    );
    assert_eq!(
        U32::<9>::affine::<32, 31, 16>(Index::constant::<15>()).get(),
        511
    );
    assert_eq!(
        U32::<11>::affine::<7, 6, 256>(Index::from_byte(u8::MAX)).get(),
        255 * 7 + 6
    );
}

#[test]
fn a_split_gives_the_low_and_high_parts_whole() {
    let (low, high) = U32::<11>::constant::<0x7ff>().split::<10, 1>();
    assert_eq!((low.get(), high.get()), (0x3ff, 1));
    let (low, high) = U32::<11>::constant::<0x3ff>().split::<10, 1>();
    assert_eq!((low.get(), high.get()), (0x3ff, 0));
    let (low, high) = U32::<11>::constant::<0x400>().split::<10, 1>();
    assert_eq!((low.get(), high.get()), (0, 1));
}

#[test]
fn little_endian_bytes_are_one_value() {
    assert_eq!(
        U32::<24>::from_le_bytes([0xfd, 0xfe, 0xff]).get(),
        0x00ff_fefd
    );
    assert_eq!(U32::<32>::from_le_bytes([1, 2, 3, 4]).get(), 0x0403_0201);
    assert_eq!(U32::<8>::from_le_bytes([0x80]).get(), 0x80);
}

/// The literal getter over a doubleword.
fn literal_wide(word: u64, start: u32, width: u32) -> u64 {
    word.wrapping_shr(start) & u64::MAX.wrapping_shr(64_u32.wrapping_sub(width))
}

/// Each word of `WORDS` in its four raw widths' carriers: the halfword,
/// the word and a doubleword whose two halves differ.
fn carriers() -> impl Iterator<Item = (u16, u32, u64)> {
    WORDS.into_iter().map(|word| {
        let half = u16::try_from(word & 0xffff).unwrap();
        let wide = u64::from(word).wrapping_mul(0x0001_0000_0001) ^ 0xa5a5_5a5a_0000_0000;
        (half, word, wide)
    })
}

fn byte_of_half<const WIDTH: u32, const START: u32>() {
    for (half, _, _) in carriers() {
        let got = U8::<WIDTH>::field_u16::<START>(half).get();
        assert_eq!(u64::from(got), literal_wide(u64::from(half), START, WIDTH));
    }
}

fn byte_of_word<const WIDTH: u32, const START: u32>() {
    for (_, word, _) in carriers() {
        let got = U8::<WIDTH>::field_u32::<START>(word).get();
        assert_eq!(u64::from(got), literal_wide(u64::from(word), START, WIDTH));
    }
}

fn byte_of_doubleword<const WIDTH: u32, const START: u32>() {
    for (_, _, wide) in carriers() {
        let got = U8::<WIDTH>::field_u64::<START>(wide).get();
        assert_eq!(u64::from(got), literal_wide(wide, START, WIDTH));
    }
}

fn byte_of_usize<const WIDTH: u32, const START: u32>() {
    for (_, word, _) in carriers() {
        let wide = usize::try_from(word).unwrap();
        let got = U8::<WIDTH>::field_usize::<START>(wide).get();
        assert_eq!(u64::from(got), literal_wide(u64::from(word), START, WIDTH));
    }
}

fn half_of_word<const WIDTH: u32, const START: u32>() {
    for (_, word, _) in carriers() {
        let got = U16::<WIDTH>::field_u32::<START>(word).get();
        assert_eq!(u64::from(got), literal_wide(u64::from(word), START, WIDTH));
    }
}

fn half_of_doubleword<const WIDTH: u32, const START: u32>() {
    for (_, _, wide) in carriers() {
        let got = U16::<WIDTH>::field_u64::<START>(wide).get();
        assert_eq!(u64::from(got), literal_wide(wide, START, WIDTH));
    }
}

fn word_of_doubleword<const WIDTH: u32, const START: u32>() {
    for (_, _, wide) in carriers() {
        let got = U32::<WIDTH>::field_u64::<START>(wide).get();
        assert_eq!(u64::from(got), literal_wide(wide, START, WIDTH));
    }
}

fn of_a_machine_word<const WIDTH: u32, const START: u32>() {
    for (_, _, wide) in carriers() {
        let word = usize::try_from(wide).unwrap();
        let expected = literal_wide(wide, START, WIDTH);
        let half = U16::<WIDTH>::field_usize::<START>(word).get();
        assert_eq!(u64::from(half), expected);
        let whole = U32::<WIDTH>::field_usize::<START>(word).get();
        assert_eq!(u64::from(whole), expected);
    }
}

/// The cut of a field out of a wider word into a narrower number equals
/// the literal getter over the wider word: at its lowest and highest
/// start and between, for one bit, an odd width and the whole raw width.
#[test]
fn a_cut_into_a_narrower_number_equals_the_literal_getter() {
    byte_of_half::<1, 0>();
    byte_of_half::<8, 8>();
    byte_of_half::<3, 13>();
    byte_of_word::<1, 31>();
    byte_of_word::<8, 0>();
    byte_of_word::<8, 8>();
    byte_of_word::<8, 24>();
    byte_of_word::<5, 11>();
    of_a_machine_word::<16, 0>();
    of_a_machine_word::<11, 21>();
    byte_of_doubleword::<8, 0>();
    byte_of_doubleword::<8, 56>();
    byte_of_doubleword::<7, 33>();
    byte_of_usize::<8, 0>();
    byte_of_usize::<8, 24>();
    byte_of_usize::<3, 29>();
    half_of_word::<16, 0>();
    half_of_word::<16, 16>();
    half_of_word::<12, 4>();
    half_of_doubleword::<16, 0>();
    half_of_doubleword::<16, 48>();
    half_of_doubleword::<9, 30>();
    word_of_doubleword::<32, 0>();
    word_of_doubleword::<32, 32>();
    word_of_doubleword::<20, 40>();
    word_of_doubleword::<1, 63>();
}

#[test]
fn ones_is_every_bit_of_the_width() {
    assert_eq!(U32::<1>::ONES.get(), 1);
    assert_eq!(U32::<5>::ONES.get(), 0x1f);
    assert_eq!(U32::<32>::ONES.get(), u32::MAX);
    assert_eq!(U8::<8>::ONES.get(), 0xff);
    assert_eq!(U32::<3>::ONES.place::<4>(0), 0x70);
}

#[test]
fn a_narrowing_of_a_word_number_keeps_its_value() {
    for value in [0, 1, 0x7f, 0xff] {
        assert_eq!(u32::from(U32::<8>::new(value).unwrap().to_u8()), value);
        assert_eq!(u32::from(U32::<8>::new(value).unwrap().to_u16()), value);
    }
    for value in [0, 0x100, 0x7fff, 0xffff] {
        assert_eq!(u32::from(U32::<16>::new(value).unwrap().to_u16()), value);
    }
    assert_eq!(U32::<3>::constant::<5>().to_u8(), 5);
}

#[test]
fn a_machine_word_number_cuts_and_places_like_the_others() {
    assert_eq!(Usize::<2>::constant::<0b11>().place::<0>(0x1000), 0x1003);
    assert_eq!(Usize::<1>::ONES.place::<3>(0), 0b1000);
    assert_eq!(Usize::<2>::ONES.place::<13>(usize::MAX), usize::MAX);
    assert_eq!(Usize::<2>::ZERO.place::<13>(usize::MAX), !0x6000);
    assert_eq!(Usize::<4>::field::<7>(0b101_1000_0000).get(), 0b1011);
    // The machine word's top bit is a field of it.
    assert_eq!(
        Usize::<1>::ONES.place::<{ usize::BITS - 1 }>(0),
        !(usize::MAX >> 1)
    );
}

#[test]
fn a_length_into_a_field_keeps_every_value_up_to_its_maximum() {
    for length in [0_usize, 1, 255, 256, 4095] {
        let bounded = crate::Length::<4095>::new(length).expect("within the maximum");
        assert_eq!(usize::from(U16::<12>::from(bounded).get()), length);
    }
    let whole = crate::Length::<{ u16::MAX as usize }>::new(usize::from(u16::MAX)).expect("max");
    assert_eq!(U16::<16>::from(whole).get(), u16::MAX);
}
