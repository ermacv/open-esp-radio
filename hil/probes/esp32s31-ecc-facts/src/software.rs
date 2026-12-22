//! The same operations by the `p256` crate, an operation at a time.
//!
//! Not through `oer-portable-curve-software`: that engine reads and writes
//! points as SEC1's encoding, whose parse ends in a `Result::unwrap`, and its
//! `Debug` tables leave the image's stacks without a bound. Here a point
//! comes from its x and the parity of its y, before the time is taken, and
//! answers with the same.

use core::ops::{Add, Mul};

use oer_hil_services_ecc_facts::{Compute, Computed, Number, SoftwareWork};
use oer_portable_crypto::curve::{Exponent, LEN};
use p256::{
    AffinePoint, FieldBytes, FieldElement, ProjectivePoint, Scalar,
    elliptic_curve::{
        PrimeField as _,
        point::{AffineCoordinates as _, DecompressPoint as _},
        subtle::Choice,
    },
};

/// A number's octets, the most significant first.
fn octets(number: &Number) -> FieldBytes {
    let mut octets = FieldBytes::default();
    for (octet, given) in octets
        .iter_mut()
        .zip(number.iter().rev().flat_map(|word| word.to_be_bytes()))
    {
        *octet = given;
    }
    octets
}

fn number(octets: &FieldBytes) -> Number {
    let mut octets = octets.iter();
    let mut number = Number::default();
    for word in number.iter_mut().rev() {
        *word = octets
            .by_ref()
            .take(4)
            .fold(0, |word, octet| (word << 8) | u32::from(*octet));
    }
    number
}

fn element(number: &Number) -> Option<FieldElement> {
    FieldElement::from_bytes(&octets(number)).into()
}

/// x and the parity of y, as numbers.
fn answer(point: ProjectivePoint) -> (Number, Number) {
    let point = point.to_affine();
    let mut parity = Number::default();
    if let Some(word) = parity.first_mut() {
        *word = u32::from(point.y_is_odd().unwrap_u8());
    }
    (number(&point.x()), parity)
}

/// Compute `request`, its operation alone between two calls of `sample`.
pub(crate) fn compute(request: &Compute, sample: impl Fn() -> u32) -> Computed {
    computed(request, sample).unwrap_or(Computed::Refused)
}

fn computed(request: &Compute, sample: impl Fn() -> u32) -> Option<Computed> {
    let x = element(&request.px)?;
    let odd = request.py.first()?.to_le_bytes()[0] & 1;
    let point: Option<AffinePoint> =
        AffinePoint::decompress(&octets(&request.px), Choice::from(odd)).into();
    let point = ProjectivePoint::from(point?);
    let power = |exponent: Exponent| (number(&raised(&x, exponent).to_bytes()), Number::default());
    Some(match request.work {
        SoftwareWork::Multiply => {
            let scalar: Option<Scalar> = Scalar::from_repr(octets(&request.k)).into();
            let scalar = scalar?;
            timed(&sample, || answer(Mul::mul(point, scalar)))
        }
        SoftwareWork::Double => timed(&sample, || answer(Add::add(point, point))),
        SoftwareWork::Root => timed(&sample, || power(Exponent::Root)),
        SoftwareWork::Inverse => timed(&sample, || power(Exponent::Inverse)),
    })
}

/// `work` between two calls of `sample`.
fn timed(sample: impl Fn() -> u32, work: impl FnOnce() -> (Number, Number)) -> Computed {
    let start = sample();
    let (x, y) = core::hint::black_box(work());
    let cycles = sample().wrapping_sub(start);
    Computed::Ended { cycles, x, y }
}

/// base^exponent, as `oer-portable-curve-software` raises it.
fn raised(base: &FieldElement, exponent: Exponent) -> FieldElement {
    let mut limbs = [0; LEN / 8];
    let octets = exponent.octets();
    let mut octets = octets.iter();
    for limb in limbs.iter_mut().rev() {
        *limb = octets
            .by_ref()
            .take(8)
            .fold(0, |limb, octet| (limb << 8) | u64::from(*octet));
    }
    base.pow_vartime(&limbs)
}
