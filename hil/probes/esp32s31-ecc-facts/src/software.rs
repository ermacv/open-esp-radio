//! The same operations by the `p256` crate, an operation at a time.
//!
//! Not through `oer-portable-crypto-software-curve`: that engine answers a point
//! with its y, which costs it a root. Here a point comes from its x and the
//! parity of its y, before the time is taken, and answers with the same, so
//! that the time is the operation's alone.

use core::ops::{Add, Mul};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_counter::Reading;

use oer_hil_services_ecc_facts::{Compute, Computed, Number, SoftwareWork};
use p256::{
    AffinePoint, FieldBytes, FieldElement, ProjectivePoint, Scalar,
    elliptic_curve::{
        PrimeField as _,
        point::{AffineCoordinates as _, DecompressPoint as _},
        subtle::Choice,
    },
};

/// (p + 1) / 4, the exponent of a root modulo p, the least significant limb
/// first.
const ROOT: [u64; 4] = [
    0x0000_0000_0000_0000,
    0x0000_0000_4000_0000,
    0x4000_0000_0000_0000,
    0x3fff_ffff_c000_0000,
];
/// p - 2, the exponent of an inverse modulo p, as [`ROOT`].
const INVERSE: [u64; 4] = [
    0xffff_ffff_ffff_fffd,
    0x0000_0000_ffff_ffff,
    0x0000_0000_0000_0000,
    0xffff_ffff_0000_0001,
];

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
pub(crate) fn compute(request: &Compute, sample: impl Fn() -> Reading<HartCycles>) -> Computed {
    computed(request, sample).unwrap_or(Computed::Refused)
}

fn computed(request: &Compute, sample: impl Fn() -> Reading<HartCycles>) -> Option<Computed> {
    let x = element(&request.px)?;
    let odd = request.py.first()?.to_le_bytes()[0] & 1;
    let point: Option<AffinePoint> =
        AffinePoint::decompress(&octets(&request.px), Choice::from(odd)).into();
    let point = ProjectivePoint::from(point?);
    let power = |exponent: &[u64; 4]| {
        (
            number(&x.pow_vartime(exponent).to_bytes()),
            Number::default(),
        )
    };
    Some(match request.work {
        SoftwareWork::Multiply => {
            let scalar: Option<Scalar> = Scalar::from_repr(octets(&request.k)).into();
            let scalar = scalar?;
            timed(&sample, || answer(Mul::mul(point, scalar)))
        }
        SoftwareWork::Double => timed(&sample, || answer(Add::add(point, point))),
        SoftwareWork::Root => timed(&sample, || power(&ROOT)),
        SoftwareWork::Inverse => timed(&sample, || power(&INVERSE)),
    })
}

/// `work` between two calls of `sample`.
fn timed(
    sample: impl Fn() -> Reading<HartCycles>,
    work: impl FnOnce() -> (Number, Number),
) -> Computed {
    let start = sample();
    let (x, y) = core::hint::black_box(work());
    let cycles = sample().since(start).count();
    Computed::Ended { cycles, x, y }
}
