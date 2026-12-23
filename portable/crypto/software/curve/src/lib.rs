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
//! `oer_portable_crypto_contracts_engine::curve`: [`run`]. A composition that has no curve
//! block chooses it; nothing answers a block's stop with it.
//!
//! Every operation takes the same steps whatever its operands: the crate's
//! scalar multiplication, complete addition and field multiplication are
//! constant-time. The map and the point of an x are the contract's own
//! procedures over that field multiplication ([`Field`]).
//!
//! A point enters by its x and the parity of its y, and leaves so too: y is
//! the contract's [`Decompression`]. The crate's encoded points, whose
//! accessors panic on a tag they do not know, are not used.

use core::ops::{Add, Mul};

use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::procedure::{
    Decompression, Mapping, Modular, Turn,
};
use oer_portable_crypto_contracts_engine::curve::{
    Candidate, Completion, FieldElement, LEN, MAP_LEN, Operation, Parity, Point, Scalar, Verdict,
};
use p256::{
    AffinePoint, FieldBytes, ProjectivePoint,
    elliptic_curve::{
        PrimeField,
        point::{AffineCoordinates, DecompressPoint},
        subtle::{Choice, ConstantTimeEq},
    },
};

/// Compute `operation` to its end.
///
/// Where the crate refuses what the operands' types prove, its own check
/// failed: there is no answer to give, and the operation ends stopped.
pub fn run<A>(operation: Operation<'_, A>) -> Completion<A> {
    match operation {
        Operation::Multiply {
            scalar,
            point,
            asked,
        } => match product(scalar, point) {
            Ok(Some((x, y))) => asked.product(x, y),
            Ok(None) => asked.stopped(EngineStopped),
            Err(stopped) => asked.stopped(stopped),
        },
        Operation::Check { x, y, asked } => match on_curve(x, y) {
            Ok(verdict) => asked.verdict(verdict),
            Err(stopped) => asked.stopped(stopped),
        },
        Operation::Add {
            first,
            second,
            asked,
        } => match sum(first, second) {
            Ok(sum) => asked.sum(sum),
            Err(stopped) => asked.stopped(stopped),
        },
        Operation::Map { value, asked } => match map(value) {
            Ok(point) => asked.mapped(&point),
            Err(stopped) => asked.stopped(stopped),
        },
        Operation::Decompress { x, y, asked } => match decompress(x, y) {
            Ok(candidate) => asked.decompressed(candidate),
            Err(stopped) => asked.stopped(stopped),
        },
    }
}

/// The crate's multiplication modulo p.
pub struct Field;

impl Modular for Field {
    fn multiply(
        &mut self,
        value: &mut FieldElement,
        by: &FieldElement,
    ) -> Result<(), EngineStopped> {
        let element = |element: &FieldElement| -> Option<p256::FieldElement> {
            p256::FieldElement::from_bytes(&FieldBytes::from(*element.octets())).into()
        };
        let product = element(value)
            .zip(element(by))
            .map(|(value, by)| value.multiply(&by).to_bytes())
            .and_then(|product| FieldElement::new(&product.into()));
        // Two elements are below p, and so is their product.
        *value = product.ok_or(EngineStopped)?;
        Ok(())
    }
}

fn map(value: &[u8; MAP_LEN]) -> Result<Point, EngineStopped> {
    let mut mapping = Mapping::new(value);
    loop {
        if let Turn::Ended(point) = mapping.turn(&mut Field)? {
            return Ok(point);
        }
    }
}

fn decompress(x: &[u8; LEN], y: &Parity) -> Result<Candidate, EngineStopped> {
    let mut search = Decompression::new(x, y);
    loop {
        if let Turn::Ended(candidate) = search.turn(&mut Field)? {
            return Ok(candidate);
        }
    }
}

/// Whether `x` and `y` are a point's: `y` is the root of its parity at `x`.
fn on_curve(x: &FieldElement, y: &FieldElement) -> Result<Verdict, EngineStopped> {
    let found = decompress(x.octets(), &Parity::of(y.octets()))?.point();
    Ok(match found {
        Some(point) if bool::from(point.y().octets().ct_eq(y.octets())) => Verdict::OnCurve,
        Some(_) | None => Verdict::Off,
    })
}

/// The crate's point of `point`.
fn projective(point: &Point) -> Result<ProjectivePoint, EngineStopped> {
    let [.., last] = point.y().octets();
    let affine: Option<AffinePoint> = AffinePoint::decompress(
        &FieldBytes::from(*point.x().octets()),
        Choice::from(last & 1),
    )
    .into();
    affine.map(ProjectivePoint::from).ok_or(EngineStopped)
}

/// The coordinates of `point`; `None` for infinity.
fn coordinates(
    point: ProjectivePoint,
) -> Result<Option<(FieldElement, FieldElement)>, EngineStopped> {
    let affine = point.to_affine();
    if bool::from(affine.is_identity()) {
        return Ok(None);
    }
    let mut parity = [0; LEN];
    let [.., last] = &mut parity;
    *last = affine.y_is_odd().unwrap_u8();
    let point = decompress(&affine.x().into(), &Parity::of(&parity))?
        .point()
        .ok_or(EngineStopped)?;
    let element = |element: &FieldElement| FieldElement::new(element.octets());
    element(point.x())
        .zip(element(point.y()))
        .map(Some)
        .ok_or(EngineStopped)
}

fn sum(
    first: &Point,
    second: &Point,
) -> Result<Option<(FieldElement, FieldElement)>, EngineStopped> {
    coordinates(Add::add(projective(first)?, projective(second)?))
}

fn product(
    scalar: &Scalar,
    point: &Point,
) -> Result<Option<(FieldElement, FieldElement)>, EngineStopped> {
    let scalar: Option<p256::Scalar> =
        p256::Scalar::from_repr(FieldBytes::from(*scalar.octets())).into();
    coordinates(Mul::mul(projective(point)?, scalar.ok_or(EngineStopped)?))
}

#[cfg(test)]
mod tests;
