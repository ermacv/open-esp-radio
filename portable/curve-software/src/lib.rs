#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! The RustCrypto P-256 arithmetic as an engine of
//! `oer_portable_crypto::curve`: [`run`]. A composition that has no curve
//! block chooses it; nothing answers a block's stop with it.
//!
//! Every operation takes the same steps whatever its operands: the crate's
//! scalar multiplication and complete addition are constant-time, and a
//! power's exponent is a public constant.

use core::ops::{Add, Mul};

use oer_portable_crypto::block::EngineStopped;
use oer_portable_crypto::curve::{
    Completion, Exponent, FieldElement, LEN, Operation, Point, Scalar, Verdict,
};
use p256::{
    AffinePoint, EncodedPoint, FieldBytes, ProjectivePoint,
    elliptic_curve::{
        PrimeField,
        sec1::{FromEncodedPoint, ToEncodedPoint},
    },
};

/// Compute `operation` to its end.
pub fn run<A>(operation: Operation<'_, A>) -> Completion<A> {
    match operation {
        Operation::Multiply {
            scalar,
            point,
            asked,
        } => match product(scalar, point) {
            Some((x, y)) => asked.product(x, y),
            // The operands' types prove a product: this crate's own check of
            // what it was given failed, and it has no answer to give.
            None => asked.stopped(EngineStopped),
        },
        Operation::Check { x, y, asked } => asked.verdict(match affine(x.octets(), y.octets()) {
            Some(_) => Verdict::OnCurve,
            None => Verdict::Off,
        }),
        Operation::Add {
            first,
            second,
            asked,
        } => match (projective(first), projective(second)) {
            (Some(first), Some(second)) => asked.sum(coordinates(Add::add(first, second))),
            // As for a product.
            _ => asked.stopped(EngineStopped),
        },
        Operation::Power {
            base,
            exponent,
            asked,
        } => match power(base, exponent) {
            Some(power) => asked.power(power),
            // As for a product.
            None => asked.stopped(EngineStopped),
        },
    }
}

/// The point of the coordinates, which [`EncodedPoint`] carries and the
/// curve's equation decides.
fn affine(x: &[u8; LEN], y: &[u8; LEN]) -> Option<AffinePoint> {
    let encoded =
        EncodedPoint::from_affine_coordinates(&FieldBytes::from(*x), &FieldBytes::from(*y), false);
    AffinePoint::from_encoded_point(&encoded).into()
}

fn projective(point: &Point) -> Option<ProjectivePoint> {
    affine(point.x().octets(), point.y().octets()).map(ProjectivePoint::from)
}

/// The coordinates of `point`; `None` for infinity.
fn coordinates(point: ProjectivePoint) -> Option<(FieldElement, FieldElement)> {
    let encoded = point.to_affine().to_encoded_point(false);
    let coordinate = |octets: &FieldBytes| FieldElement::new(octets.as_ref());
    Some((coordinate(encoded.x()?)?, coordinate(encoded.y()?)?))
}

fn product(scalar: &Scalar, point: &Point) -> Option<(FieldElement, FieldElement)> {
    let scalar: Option<p256::Scalar> =
        p256::Scalar::from_repr(FieldBytes::from(*scalar.octets())).into();
    coordinates(Mul::mul(projective(point)?, scalar?))
}

fn power(base: &FieldElement, exponent: Exponent) -> Option<FieldElement> {
    let base: Option<p256::FieldElement> =
        p256::FieldElement::from_bytes(&FieldBytes::from(*base.octets())).into();
    let mut limbs = [0; LEN / 8];
    let octets = exponent.octets();
    // Least significant limb first.
    let mut octets = octets.iter();
    for limb in limbs.iter_mut().rev() {
        *limb = octets
            .by_ref()
            .take(8)
            .fold(0, |limb, octet| (limb << 8) | u64::from(*octet));
    }
    FieldElement::new(&base?.pow_vartime(&limbs).to_bytes().into())
}

#[cfg(test)]
mod tests;
