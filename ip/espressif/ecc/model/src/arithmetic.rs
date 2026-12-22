//! What the block computes, by the `p256` crate, on numbers as its memories
//! hold them: the least significant word first.

use core::ops::{Add, Mul};

use oer_ip_espressif_ecc_block::Number;
use p256::{
    AffinePoint, FieldBytes, FieldElement, ProjectivePoint, Scalar, U256,
    elliptic_curve::{
        ops::Reduce,
        point::{AffineCoordinates as _, DecompressPoint as _},
        subtle::Choice,
    },
};

pub(crate) const ZERO: Number = [0; 8];

/// The coefficient b, most significant octet first.
///
/// SOURCE: NIST SP 800-186, 3.2.1.3 (P-256).
const B: [u8; 32] = [
    0x5a, 0xc6, 0x35, 0xd8, 0xaa, 0x3a, 0x93, 0xe7, 0xb3, 0xeb, 0xbd, 0x55, 0x76, 0x98, 0x86, 0xbc,
    0x65, 0x1d, 0x06, 0xb0, 0xcc, 0x53, 0xb0, 0xf6, 0x3b, 0xce, 0x3c, 0x3e, 0x27, 0xd2, 0x60, 0x4b,
];

fn octets(number: &Number) -> FieldBytes {
    let mut octets = FieldBytes::default();
    let given = number.iter().rev().flat_map(|word| word.to_be_bytes());
    for (octet, given) in octets.iter_mut().zip(given) {
        *octet = given;
    }
    octets
}

fn number(octets: &FieldBytes) -> Number {
    let mut octets = octets.iter();
    let mut number = ZERO;
    for word in number.iter_mut().rev() {
        *word = octets
            .by_ref()
            .take(4)
            .fold(0, |word, octet| (word << 8) | u32::from(*octet));
    }
    number
}

/// The element of a number; none from p on.
fn element(number: &Number) -> Option<FieldElement> {
    FieldElement::from_bytes(&octets(number)).into()
}

/// The point of two coordinates; none off the curve.
fn point(x: &Number, y: &Number) -> Option<ProjectivePoint> {
    let odd = Choice::from(u8::try_from(y.first()? & 1).ok()?);
    let affine: Option<AffinePoint> = AffinePoint::decompress(&octets(x), odd).into();
    is_on_curve(x, y).then_some(ProjectivePoint::from(affine?))
}

/// The affine coordinates of `point`, zeros for infinity: what the block
/// shows for it (`HW718_S31_ECC_20261222`).
fn coordinates(point: ProjectivePoint) -> (Number, Number) {
    let affine = point.to_affine();
    if bool::from(affine.is_identity()) {
        return (ZERO, ZERO);
    }
    let x = affine.x();
    let y = Option::<FieldElement>::from(FieldElement::from_bytes(&x))
        .and_then(|x| Option::<FieldElement>::from(right_side(&x).sqrt()))
        .map(|y| {
            let odd = bool::from(y.is_odd());
            if odd == bool::from(affine.y_is_odd()) {
                y
            } else {
                y.neg()
            }
        });
    (number(&x), y.map_or(ZERO, |y| number(&y.to_bytes())))
}

/// x^3 - 3 x + b.
fn right_side(x: &FieldElement) -> FieldElement {
    let b = Option::<FieldElement>::from(FieldElement::from_bytes(&FieldBytes::from(B)))
        .unwrap_or(FieldElement::ZERO);
    let three = x.double().add(x);
    x.square().multiply(x).add(&three.neg()).add(&b)
}

pub(crate) fn is_on_curve(x: &Number, y: &Number) -> bool {
    let sides = element(x).zip(element(y));
    sides.is_some_and(|(x, y)| y.square().to_bytes() == right_side(&x).to_bytes())
}

/// k P: zeros for a k of zero modulo n; none for a P off the curve, whose
/// answer has no meaning.
pub(crate) fn product(k: &Number, x: &Number, y: &Number) -> Option<(Number, Number)> {
    let k = <Scalar as Reduce<U256>>::reduce_bytes(&octets(k));
    Some(coordinates(Mul::mul(point(x, y)?, k)))
}

/// P + Q for an affine P and a Jacobian Q, infinity for a `z` of zero; none
/// off the curve.
pub(crate) fn sum(p: (&Number, &Number), q: [&Number; 3]) -> Option<(Number, Number)> {
    let first = point(p.0, p.1)?;
    let [x, y, z] = q.map(element);
    let (x, y, z) = (x?, y?, z?);
    let Some(inverse) = Option::<FieldElement>::from(z.invert()) else {
        return Some(coordinates(first));
    };
    let square = inverse.square();
    let second = point(
        &number(&x.multiply(&square).to_bytes()),
        &number(&y.multiply(&square).multiply(&inverse).to_bytes()),
    )?;
    Some(coordinates(Add::add(first, second)))
}

/// a b modulo p; none for a number from p on, which no caller gives.
pub(crate) fn modular(a: &Number, b: &Number) -> Option<Number> {
    Some(number(&element(a)?.multiply(&element(b)?).to_bytes()))
}
