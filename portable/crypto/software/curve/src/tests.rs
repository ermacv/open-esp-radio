use oer_portable_crypto_contracts_engine::curve::{self, Kind, ORDER, Request, Step};
use p256::elliptic_curve::subtle::ConditionallySelectable;

use super::*;

struct Asker;

/// The answer to what `step` asks.
fn answer<'s, S>(step: &'s S) -> <S::Kind as Kind>::Answer
where
    S: Step<Lent<'s> = ()>,
{
    match run(step.ask((), &Asker).into_operation()).answer(step) {
        Ok(answer) => answer,
        Err(EngineStopped) => panic!("software does not stop"),
    }
}

struct Times<'s>(&'s Scalar, &'s Point);
struct Plus<'s>(&'s Point, &'s Point);
struct Mapped([u8; MAP_LEN]);
struct Of([u8; LEN], Parity);
struct IsPoint<'s>(&'s FieldElement, &'s FieldElement);

impl Step for Times<'_> {
    type Kind = curve::Multiply;
    type Lent<'a>
        = ()
    where
        Self: 'a;
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Self::Kind> {
        Request::multiply(by, self.0, self.1)
    }
}

impl Step for Plus<'_> {
    type Kind = curve::Add;
    type Lent<'a>
        = ()
    where
        Self: 'a;
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Self::Kind> {
        Request::add(by, self.0, self.1)
    }
}

impl Step for Mapped {
    type Kind = curve::Map;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Self::Kind> {
        Request::map(by, &self.0)
    }
}

impl Step for Of {
    type Kind = curve::Decompress;
    type Lent<'a> = ();
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Self::Kind> {
        Request::decompress(by, &self.0, &self.1)
    }
}

impl Step for IsPoint<'_> {
    type Kind = curve::Check;
    type Lent<'a>
        = ()
    where
        Self: 'a;
    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Self::Kind> {
        Request::check(by, self.0, self.1)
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
    answer(&Times(by, point))
}

fn add(first: &Point, second: &Point) -> Option<Point> {
    answer(&Plus(first, second))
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
    let check = |x: &FieldElement, y: &FieldElement| answer(&IsPoint(x, y)).is_some();
    assert!(check(g.x(), g.y()));
    assert!(check(g.x(), g.negated().y()));
    assert!(!check(g.y(), g.x()));
    let zero = FieldElement::new(&[0; LEN]).unwrap();
    assert!(!check(&zero, &zero));
}

/// Octets without a pattern that are the same in every run.
struct Octets(u64);

impl Octets {
    fn draw<const N: usize>(&mut self) -> [u8; N] {
        core::array::from_fn(|_| {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0.to_be_bytes()[0]
        })
    }
}

fn field(octets: &[u8; LEN]) -> Option<p256::FieldElement> {
    p256::FieldElement::from_bytes(&FieldBytes::from(*octets)).into()
}

/// x^3 - 3 x + b, by the crate's field.
fn right_side(x: &p256::FieldElement) -> p256::FieldElement {
    let g = Point::GENERATOR;
    let of = |x: &p256::FieldElement| {
        x.square()
            .multiply(x)
            .sub(&p256::FieldElement::from_u64(3).multiply(x))
    };
    // b, from the generator.
    let (gx, gy) = (
        field(g.x().octets()).unwrap(),
        field(g.y().octets()).unwrap(),
    );
    of(x).add(&gy.square().sub(&of(&gx)))
}

/// The root of `square` whose parity is `odd`, by the crate's square root.
fn root(square: &p256::FieldElement, odd: Choice) -> Option<p256::FieldElement> {
    let root: Option<p256::FieldElement> = square.sqrt().into();
    root.map(|y| {
        let opposite = p256::FieldElement::ZERO.sub(&y);
        p256::FieldElement::conditional_select(&opposite, &y, y.is_odd().ct_eq(&odd))
    })
}

/// Against the crate's own square root, for numbers without a pattern: about
/// half of them have a point.
#[test]
fn the_point_of_an_x_is_the_one_of_the_crate_s_root() {
    let mut octets = Octets(0x718);
    let mut found = 0;
    for _ in 0..200 {
        let x: [u8; LEN] = octets.draw();
        let y: [u8; LEN] = octets.draw();
        let candidate = answer(&Of(x, Parity::of(&y))).point();
        let expected = field(&x)
            .and_then(|x| root(&right_side(&x), Choice::from(y[LEN - 1] & 1)))
            .map(|y| <[u8; LEN]>::from(y.to_bytes()));
        found += usize::from(expected.is_some());
        assert_eq!(candidate.map(|point| *point.y().octets()), expected);
    }
    assert!((60..140).contains(&found));
}

/// Against the method's steps by the crate's inverse and square root, one
/// operation each, as the standard writes them.
#[test]
fn a_map_is_the_method_s_by_the_crate_s_inverse_and_root() {
    let of = p256::FieldElement::from_u64;
    let zero = p256::FieldElement::ZERO;
    let radix = of(256);
    let b = right_side(&zero);
    let (a, z) = (zero.sub(&of(3)), zero.sub(&of(10)));
    let mut octets = Octets(0x725);
    for _ in 0..200 {
        let value: [u8; MAP_LEN] = octets.draw();
        // The value modulo p, octet by octet.
        let u = value.iter().fold(zero, |u, octet| {
            u.multiply(&radix).add(&of(u64::from(*octet)))
        });
        let zu2 = z.multiply(&u.square());
        let inverse = zu2.square().add(&zu2).invert().unwrap();
        let x1 = zero
            .sub(&b)
            .multiply(&a.invert().unwrap())
            .multiply(&p256::FieldElement::ONE.add(&inverse));
        let (x, y) = [x1, zu2.multiply(&x1)]
            .into_iter()
            .find_map(|x| Some((x, root(&right_side(&x), u.is_odd())?)))
            .unwrap();
        let point = answer(&Mapped(value));
        assert_eq!(point.x().octets(), &<[u8; LEN]>::from(x.to_bytes()));
        assert_eq!(point.y().octets(), &<[u8; LEN]>::from(y.to_bytes()));
    }
}
