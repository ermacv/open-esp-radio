use super::*;

/// 2 G. SOURCE: NIST's P-256 point multiplication examples (k = 2).
const TWICE: (Number, Number) = (
    [
        0x4766_9978,
        0xa60b_48fc,
        0x77f2_1b35,
        0xc089_69e2,
        0x04b5_1ac3,
        0x8a52_3803,
        0x8d03_4f7e,
        0x7cf2_7b18,
    ],
    [
        0x2278_73d1,
        0x9e04_b79d,
        0x3ce9_8229,
        0xba7d_ade6,
        0x9f74_30db,
        0x293d_9ac6,
        0xdb8e_d040,
        0x0777_5510,
    ],
);

fn generator() -> reference::Point {
    let x = [
        0xd898_c296,
        0xf4a1_3945,
        0x2deb_33a0,
        0x7703_7d81,
        0x63a4_40f2,
        0xf8bc_e6e5,
        0xe12c_4247,
        0x6b17_d1f2,
    ];
    let y = [
        0x37bf_51f5,
        0xcbb6_4068,
        0x6b31_5ece,
        0x2bce_3357,
        0x7c0f_9e16,
        0x8ee7_eb4a,
        0xfe1a_7f9b,
        0x4fe3_42e2,
    ];
    reference::Point::of(&x, &y).expect("the generator")
}

#[test]
fn the_reference_agrees_with_a_published_product() {
    let generator = generator();
    assert_eq!(generator.times(&[2, 0, 0, 0, 0, 0, 0, 0]).words(), TWICE);
    assert_eq!(generator.plus(&generator).words(), TWICE);
}

#[test]
fn the_order_s_neighbours_give_the_point_and_its_opposite() {
    let point = Draw::new().point();
    let (x, y) = point.words();
    let (opposite_x, opposite_y) = point.times(&minus_one(&ORDER)).words();
    assert_eq!((opposite_x, opposite_y), point.negated().words());
    assert_eq!(x, opposite_x);
    assert_ne!(y, opposite_y);
    assert_eq!(point.times(&plus_one(&ORDER)).words(), (x, y));
}

#[test]
fn a_root_s_square_is_the_base_of_a_square() {
    let base = Draw::new().point().words().0;
    let square = reference::product(&base, &base);
    let root = reference::root(&square);
    assert_eq!(reference::product(&root, &root), square);
    assert_eq!(
        reference::product(&reference::quotient(&ONE, &base), &base),
        ONE
    );
    assert_eq!(reference::quotient(&ONE, &ZERO), ZERO);
}

#[test]
fn a_block_is_the_standard_s_example() {
    // SOURCE: FIPS 197, appendix B.
    let words = |bytes: [u8; 16]| -> [u32; 4] {
        core::array::from_fn(|index| {
            u32::from_le_bytes(bytes[index * 4..][..4].try_into().unwrap())
        })
    };
    let key = words([
        0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f,
        0x3c,
    ]);
    let input = words([
        0x32, 0x43, 0xf6, 0xa8, 0x88, 0x5a, 0x30, 0x8d, 0x31, 0x31, 0x98, 0xa2, 0xe0, 0x37, 0x07,
        0x34,
    ]);
    let output = words([
        0x39, 0x25, 0x84, 0x1d, 0x02, 0xdc, 0x09, 0xfb, 0xdc, 0x11, 0x85, 0x97, 0x19, 0x6a, 0x0b,
        0x32,
    ]);
    assert_eq!(reference::encrypted(key, input, 1), output);
}

#[test]
fn a_result_is_met_by_itself_alone() {
    let mut draw = Draw::new();
    for (work, name) in WORKS {
        let (operands, expected) = drawn(&mut draw, work);
        let mut end = End {
            cycles: 0,
            on_curve: false,
            memories: operands,
        };
        assert!(!expected.met(&end), "{name}: the operands are no result");
        match expected {
            Expected::Point((x, y)) => (end.memories.px, end.memories.py) = (x, y),
            Expected::OnCurve => end.on_curve = true,
            Expected::Py(number) => end.memories.py = number,
        }
        assert!(expected.met(&end), "{name}");
    }
}

#[test]
fn a_spread_keeps_its_least_its_most_and_its_mean() {
    let mut spread = Spread::EMPTY;
    for cycles in [5, 3, 10] {
        spread.add(Ticks::new(cycles));
    }
    assert_eq!(
        spread.value(),
        json!({ "count": 3, "least": 3, "most": 10, "mean": 6 })
    );
}

#[test]
fn a_map_is_the_standard_s_example() {
    // SOURCE: RFC 9380, J.1.1 (P256_XMD:SHA-256_SSWU_RO_, msg = ""): u[0], Q0.
    let words = |digits: &str| -> Number {
        core::array::from_fn(|word| {
            u32::from_str_radix(digits.get(8 * (7 - word)..8 * (8 - word)).unwrap(), 16).unwrap()
        })
    };
    let mut value = [0; 12];
    value[..8].copy_from_slice(&words(
        "ad5342c66a6dd0ff080df1da0ea1c04b96e0330dd89406465eeba11582515009",
    ));
    let point = Point {
        x: words("ab640a12220d3ff283510ff3f4b1953d09fad35795140b1c5d64f313967934d5"),
        y: words("dccb558863804a881d4fff3455716c836cef230e5209594ddd33d85c565b19b1"),
    };
    assert_eq!(given(reference::Point::mapped(&value)), point);
}

#[test]
fn an_x_has_two_points_or_none() {
    let point = given(Draw::new().point());
    let of = |x, parity| reference::Point::decompressed(x, parity).map(given);
    let [odd, even] = [Parity::Odd, Parity::Even].map(|parity| of(&point.x, parity));
    let (odd, even) = (odd.expect("one point"), even.expect("the other"));
    assert!(odd.y[0] & 1 == 1 && even.y[0] & 1 == 0);
    assert!(point == odd || point == even);
    assert_eq!(of(&PRIME, Parity::Even), None);
}

#[test]
fn two_ends_are_one_moment_but_for_a_cycle_of_the_block() {
    let seen = |latest_running, earliest_ended| Seen {
        latest_running: Ticks::new(latest_running),
        earliest_ended: Ticks::new(earliest_ended),
    };
    let end = seen(1_003, 998);
    assert!(at_once(end, end));
    assert!(at_once(end, seen(1_006, 1_001)));
    // Seen to run nine cycles after the other had ended, whichever is asked first.
    let later = seen(1_007, 1_004);
    assert!(!at_once(end, later) && !at_once(later, end));
}

#[test]
fn the_compared_operands_are_numbers_of_the_field() {
    let below = |number: &Number| number.iter().rev().lt(PRIME.iter().rev());
    for (name, px, py) in chosen(&mut Draw::new()) {
        assert!(below(&px) && below(&py), "{name}");
    }
}

/// The one block of "abc". SOURCE: NIST's examples of FIPS 180-4 for SHA-1 and SHA-256.
#[test]
fn the_reference_s_hashes_are_the_standard_s_examples() {
    let mut block = [0; 16];
    block[0] = u32::from_le_bytes(*b"abc\x80");
    block[15] = 24_u32.swap_bytes();
    let digest = |kind| -> Vec<u32> {
        reference::hashed(kind, block, 1)
            .into_iter()
            .map(u32::swap_bytes)
            .collect()
    };
    assert_eq!(
        digest(HashKind::Sha1),
        [
            0xa999_3e36,
            0x4706_816a,
            0xba3e_2571,
            0x7850_c26c,
            0x9cd0_d89d
        ]
    );
    assert_eq!(
        digest(HashKind::Sha256),
        [
            0xba78_16bf,
            0x8f01_cfea,
            0x4141_40de,
            0x5dae_2223,
            0xb003_61a3,
            0x9617_7a9c,
            0xb410_ff61,
            0xf200_15ad
        ]
    );
}
