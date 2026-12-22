use std::vec::Vec;

use super::*;
use crate::curve::sum;

/// A product by 256 doublings and sums: no engine's, and slow. It stops at
/// the product `stop`, counted from zero.
struct Doubling {
    products: usize,
    stop: Option<usize>,
}

impl Modular for Doubling {
    fn multiply(
        &mut self,
        value: &mut FieldElement,
        by: &FieldElement,
    ) -> Result<(), EngineStopped> {
        let stops = self.stop == Some(self.products);
        self.products += 1;
        let mut all = FieldElement::ZERO;
        for octet in by.octets() {
            for bit in (0..8).rev() {
                all = all.plus(&all);
                if octet >> bit & 1 == 1 {
                    all = all.plus(value);
                }
            }
        }
        *value = all;
        if stops { Err(EngineStopped) } else { Ok(()) }
    }
}

/// A procedure turned to its end: its answer and the products of each turn.
fn run<T>(
    mut turn: impl FnMut(&mut Doubling) -> Result<Turn<T>, EngineStopped>,
) -> (T, Vec<usize>) {
    let mut by = Doubling {
        products: 0,
        stop: None,
    };
    let mut turns = Vec::new();
    loop {
        let before = by.products;
        let turned = turn(&mut by).unwrap();
        turns.push(by.products - before);
        if let Turn::Ended(answer) = turned {
            return (answer, turns);
        }
    }
}

fn hex(text: &str) -> [u8; LEN] {
    core::array::from_fn(|octet| {
        u8::from_str_radix(text.get(2 * octet..2 * octet + 2).unwrap(), 16).unwrap()
    })
}

/// The number of `octets` as a value to map.
fn wide(octets: &[u8; LEN]) -> [u8; MAP_LEN] {
    let mut value = [0; MAP_LEN];
    value[MAP_LEN - LEN..].copy_from_slice(octets);
    value
}

/// The value, u and its point. The first two are RFC 9380's, J.1.1 (the
/// empty message: u[0], Q0 and u[1], Q1). The next three have a denominator
/// of zero: u of zero, and both u whose square is 1 / 10; the last is above
/// p. Those come from the method's own steps in integers of any size, which
/// give the RFC's points too.
fn maps() -> [([u8; MAP_LEN], [u8; LEN], [u8; LEN]); 6] {
    let exceptional = hex("a528bd8696bdaf996c65b982d94959d3146fe6a020693090bdba13132375f224");
    let even = hex("0e5fb73d16791ce358fb5adb2d33668a3b24099fd8d401f6685e0e994fb4d756");
    [
        (
            wide(&hex(
                "ad5342c66a6dd0ff080df1da0ea1c04b96e0330dd89406465eeba11582515009",
            )),
            hex("ab640a12220d3ff283510ff3f4b1953d09fad35795140b1c5d64f313967934d5"),
            hex("dccb558863804a881d4fff3455716c836cef230e5209594ddd33d85c565b19b1"),
        ),
        (
            wide(&hex(
                "8c0f1d43204bd6f6ea70ae8013070a1518b43873bcd850aafa0a9e220e2eea5a",
            )),
            hex("51cce63c50d972a6e51c61334f0f4875c9ac1cd2d3238412f84e31da7d980ef5"),
            hex("b45d1a36d00ad90e5ec7840a60a4de411917fbe7c82c3949a6e699e5a1b66aac"),
        ),
        ([0; MAP_LEN], exceptional, even),
        (
            wide(&hex(
                "6a2ad82cb63723a45240b38f44a655548d3eb001452a9dd42eb847959c613926",
            )),
            exceptional,
            even,
        ),
        (
            wide(&hex(
                "95d527d249c8dc5cadbf4c70bb59aaab72c14fffbad5622bd147b86a639ec6d9",
            )),
            exceptional,
            *FieldElement::ZERO.minus(&FieldElement(even)).octets(),
        ),
        (
            [0xff; MAP_LEN],
            hex("e1514cb18af0101e1451639138fd1c89f7472f77c0db009c3656ae2b29175d27"),
            hex("c92c05e0195cc4d48acaf91a7f867448191177a68b8e0573add63d1d31b61d3d"),
        ),
    ]
}

/// The point, and the same turns of the same products for every value.
#[test]
fn a_map_is_the_standard_s_by_the_same_steps_for_every_value() {
    for (value, x, y) in maps() {
        let mut mapping = Mapping::new(&value);
        let (point, turns) = run(|by| mapping.turn(by));
        assert_eq!(point.x().octets(), &x);
        assert_eq!(point.y().octets(), &y);
        assert_eq!(turns.len(), Mapping::TURNS);
        assert_eq!(turns.iter().sum::<usize>(), Mapping::PRODUCTS);
        assert!(turns.iter().all(|products| *products <= TURN_PRODUCTS));
        // 33 turns are the power's.
        assert_eq!(turns[..3], [8, 4, 8]);
        assert_eq!(turns[Mapping::TURNS - 3..], [8, 7, 3]);
    }
    assert_eq!((Mapping::PRODUCTS, Mapping::TURNS), (286, 37));
}

/// x of a point with each parity, an x the equation has no root for, and a
/// number from p on, whose remainder has one.
#[test]
fn a_decompression_finds_the_point_of_an_x_below_p_alone() {
    let g = Point::GENERATOR;
    let opposite = g.negated();
    let five = *const { small(5) }.octets();
    let (above, carry) = sum(&PRIME, &five);
    assert_eq!(carry, 0);
    let one = *const { small(1) }.octets();
    for (x, y, point) in [
        (*g.x().octets(), g.y(), Some(&g)),
        (*g.x().octets(), opposite.y(), Some(&opposite)),
        (one, g.y(), None),
        (above, g.y(), None),
        ([0xff; LEN], g.y(), None),
    ] {
        let mut search = Decompression::new(&x, &Parity::of(y.octets()));
        let (candidate, turns) = run(|by| search.turn(by));
        let found = candidate.point();
        assert_eq!(
            found.as_ref().map(|found| found.y().octets()),
            point.map(|point| point.y().octets()),
            "{x:02x?}"
        );
        if let Some(found) = found {
            assert_eq!(found.x().octets(), &x);
        }
        assert_eq!(turns.len(), Decompression::TURNS);
        assert_eq!(turns.iter().sum::<usize>(), Decompression::PRODUCTS);
        assert!(turns.iter().all(|products| *products <= TURN_PRODUCTS));
    }
    assert_eq!((Decompression::PRODUCTS, Decompression::TURNS), (268, 35));
    // Five has a root itself: the number above p had none for its size.
    let mut search = Decompression::new(&five, &Parity::of(&one));
    let (candidate, _) = run(|by| search.turn(by));
    assert_eq!(candidate.point().unwrap().y().parity(), 1);
}

/// A stop at any product is the turn's error, and nothing is asked after it
/// in that turn.
#[test]
fn a_stop_at_any_product_ends_the_turn() {
    // Every product of the ends, and some of the power.
    let ends = |products: usize| {
        (0..13)
            .chain([100])
            .chain(products - 13..products)
            .collect::<Vec<_>>()
    };
    for stop in ends(Mapping::PRODUCTS) {
        let mut mapping = Mapping::new(&[7; MAP_LEN]);
        let mut by = Doubling {
            products: 0,
            stop: Some(stop),
        };
        while let Ok(turned) = mapping.turn(&mut by) {
            assert!(matches!(turned, Turn::Going));
        }
        assert_eq!(by.products, stop + 1);
    }
    for stop in ends(Decompression::PRODUCTS) {
        let mut search = Decompression::new(&[7; LEN], &Parity::of(&[0; LEN]));
        let mut by = Doubling {
            products: 0,
            stop: Some(stop),
        };
        while let Ok(turned) = search.turn(&mut by) {
            assert!(matches!(turned, Turn::Going));
        }
        assert_eq!(by.products, stop + 1);
    }
}

#[test]
fn the_constants_are_what_they_say() {
    let mut by = Doubling {
        products: 0,
        stop: None,
    };
    let ten = product(&mut by, &ROOT_OF_MINUS_Z, &ROOT_OF_MINUS_Z).unwrap();
    assert_eq!(ten.octets(), const { small(MINUS_Z) }.octets());
    // The generator is on the curve of B.
    let g = Point::GENERATOR;
    let (x, y) = (g.x(), g.y());
    let square = product(&mut by, x, x).unwrap().minus(&small(3));
    let side = product(&mut by, &square, x).unwrap().plus(&B);
    assert_eq!(product(&mut by, y, y).unwrap().octets(), side.octets());
}

#[test]
fn what_a_procedure_holds_erases_itself() {
    fn wipes_on_drop<T: ZeroizeOnDrop>() {}
    wipes_on_drop::<Raising>();
    wipes_on_drop::<Chosen>();
    wipes_on_drop::<Number>();
}
