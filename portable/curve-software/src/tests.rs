use oer_portable_crypto::curve::{Answer, ORDER, PRIME};

use super::*;

struct Asker;

fn answer(operation: Operation<'_, Asker>) -> Answer {
    match run(operation).into_answer() {
        Ok(answer) => answer,
        Err(EngineStopped) => panic!("software does not stop"),
    }
}

fn scalar(octets: [u8; LEN]) -> Scalar {
    Scalar::new(&octets).unwrap()
}

fn small(value: u8) -> [u8; LEN] {
    let mut octets = [0; LEN];
    octets[LEN - 1] = value;
    octets
}

fn multiply(by: &Scalar, point: &Point) -> Point {
    match answer(Operation::multiply(&Asker, by, point)) {
        Answer::Product(product) => product,
        _ => panic!("a product answers a multiplication"),
    }
}

fn add(first: &Point, second: &Point) -> Option<Point> {
    match answer(Operation::add(&Asker, first, second)) {
        Answer::Sum(sum) => sum,
        _ => panic!("a sum answers an addition"),
    }
}

fn power(base: &[u8; LEN], exponent: Exponent) -> [u8; LEN] {
    let base = FieldElement::new(base).unwrap();
    match answer(Operation::power(&Asker, &base, exponent)) {
        Answer::Power(power) => *power.octets(),
        _ => panic!("a power answers a power"),
    }
}

fn hex(text: &str) -> [u8; LEN] {
    core::array::from_fn(|octet| {
        u8::from_str_radix(text.get(2 * octet..2 * octet + 2).unwrap(), 16).unwrap()
    })
}

/// 2 G as the published point-multiplication examples of P-256 give it, and
/// the group's own relations.
#[test]
fn multiples_of_the_generator_are_the_published_ones() {
    let g = Point::GENERATOR;
    let two = multiply(&scalar(small(2)), &g);
    assert_eq!(
        two.x().octets(),
        &hex("7cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978")
    );
    assert_eq!(
        two.y().octets(),
        &hex("07775510db8ed040293d9ac69f7430dbba7dade63ce982299e04b79d227873d1")
    );
    let one = multiply(&scalar(small(1)), &g);
    assert_eq!(one.x().octets(), g.x().octets());
    assert_eq!(one.y().octets(), g.y().octets());
    // (n - 1) G is -G.
    let mut last = ORDER;
    last[LEN - 1] -= 1;
    let opposite = multiply(&scalar(last), &g);
    assert_eq!(opposite.x().octets(), g.x().octets());
    assert_eq!(opposite.y().octets(), g.negated().y().octets());
}

#[test]
fn a_sum_is_a_point_but_of_opposite_ones() {
    let g = Point::GENERATOR;
    // One point twice, and two points.
    let two = add(&g, &g).unwrap();
    assert_eq!(
        two.x().octets(),
        multiply(&scalar(small(2)), &g).x().octets()
    );
    let three = add(&two, &g).unwrap();
    assert_eq!(
        three.y().octets(),
        multiply(&scalar(small(3)), &g).y().octets()
    );
    assert!(add(&g, &g.negated()).is_none());
}

#[test]
fn a_check_tells_a_point_from_other_coordinates() {
    let g = Point::GENERATOR;
    let check = |x: &FieldElement, y: &FieldElement| match answer(Operation::check(&Asker, x, y)) {
        Answer::Checked(point) => point.is_some(),
        _ => panic!("a verdict answers a check"),
    };
    assert!(check(g.x(), g.y()));
    assert!(check(g.x(), g.negated().y()));
    assert!(!check(g.y(), g.x()));
    let zero = FieldElement::new(&[0; LEN]).unwrap();
    assert!(!check(&zero, &zero));
}

/// The root of a square, a candidate that is none for another, and the
/// inverse, of zero too.
#[test]
fn powers_are_the_candidate_root_and_the_inverse() {
    // 4 has the root 2 or p - 2.
    let root = power(&small(4), Exponent::Root);
    let mut opposite = PRIME;
    opposite[LEN - 1] -= 2;
    assert!(root == small(2) || root == opposite);
    // 3 has no root modulo p; the candidate is an element all the same.
    let none = p256::FieldElement::from_u64(3);
    let candidate = power(&small(3), Exponent::Root);
    let candidate: Option<p256::FieldElement> =
        p256::FieldElement::from_bytes(&FieldBytes::from(candidate)).into();
    let square = candidate.unwrap().square();
    assert_eq!(bool::from(none.sqrt().is_some()), square == none);
    let half = power(&small(2), Exponent::Inverse);
    let half: Option<p256::FieldElement> =
        p256::FieldElement::from_bytes(&FieldBytes::from(half)).into();
    assert_eq!(half.unwrap().double(), p256::FieldElement::ONE);
    assert_eq!(power(&small(0), Exponent::Inverse), small(0));
    assert_eq!(power(&small(0), Exponent::Root), small(0));
}
