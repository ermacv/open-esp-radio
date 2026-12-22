//! What a step computes of SAE itself: arithmetic modulo the curve's prime
//! and order, by the same steps for every value. Points, roots and inverses
//! are operations of a curve engine ([`oer_portable_crypto::curve`]).

use oer_portable_crypto::curve;

use super::{
    Choice, ConditionallySelectable, ConstantTimeEq, Eui48, FieldBytes, FieldElement,
    H2E_PWD_VALUE_LEN, Neg, ORDER_MINUS_ONE, PrimeField, SAE_PRIME_LEN, SSWU_Z, Scalar, U256,
    Zeroize, ZeroizeOnDrop, curve_rhs, hkdf_expand, hmac_sha256, kdf_sha256, max_min, reduce_wide,
};

/// A constant of the field, its four limbs most significant first.
const fn constant([a, b, c, d]: [u64; 4]) -> FieldElement {
    let radix = FieldElement::from_u64(u64::MAX).add(&FieldElement::ONE);
    FieldElement::from_u64(a)
        .multiply(&radix)
        .add(&FieldElement::from_u64(b))
        .multiply(&radix)
        .add(&FieldElement::from_u64(c))
        .multiply(&radix)
        .add(&FieldElement::from_u64(d))
}

/// `-b / a` of the simplified SWU map, with the curve's a of -3: b / 3.
const MINUS_B_OVER_A: FieldElement = constant([
    0x7397_6747_e368_dbf8,
    0x3bf9_3f1c_7cdd_823e,
    0xcc5f_023b_441b_e5a7,
    0x6944_bebf_629b_756e,
]);

/// `b / (z a)` of the map, with its z of -10: b / 30.
const B_OVER_ZA: FieldElement = constant([
    0xa528_bd86_96bd_af99,
    0x6c65_b982_d949_59d3,
    0x146f_e6a0_2069_3090,
    0xbdba_1313_2375_f224,
]);

/// The field element that an engine's one names.
pub(super) fn field(element: &curve::FieldElement) -> FieldElement {
    // Below p by its type: the two crates name one number.
    FieldElement::from_bytes(&FieldBytes::from(*element.octets())).unwrap_or(FieldElement::ZERO)
}

/// `element` as an engine takes it.
pub(super) fn operand(element: &FieldElement) -> curve::FieldElement {
    curve::FieldElement::reduced(&element.to_bytes().into())
}

/// `y`, or its negation when their parity is not `odd`.
pub(super) fn of_parity(y: &FieldElement, odd: Choice) -> FieldElement {
    FieldElement::conditional_select(&y.neg(), y, y.is_odd().ct_eq(&odd))
}

/// Whether `candidate` is a root of `square`.
pub(super) fn is_root(candidate: &FieldElement, square: &FieldElement) -> Choice {
    candidate.square().ct_eq(square)
}

/// One of the two random numbers of a Commit, above 1, or their sum modulo
/// n, which a Commit's scalar is: IEEE Std 802.11-2020, 12.4.5.3 and
/// 12.4.5.4 admit neither 0 nor 1.
pub(super) fn above_one(octets: &[u8; SAE_PRIME_LEN]) -> Option<curve::Scalar> {
    let [rest @ .., last] = octets;
    let one = rest.iter().fold(last ^ 1, |all, octet| all | octet) == 0;
    curve::Scalar::new(octets).filter(|_| !one)
}

/// `first + second` modulo n, when it may be a Commit's scalar.
pub(super) fn commit_scalar(
    first: &curve::Scalar,
    second: &curve::Scalar,
) -> Option<curve::Scalar> {
    above_one(&scalar_sum(first, second))
}

/// `first + second` modulo n.
pub(super) fn scalar_sum(first: &curve::Scalar, second: &curve::Scalar) -> [u8; SAE_PRIME_LEN] {
    core::ops::Add::add(scalar(first), scalar(second))
        .to_bytes()
        .into()
}

/// `scalar` for this arithmetic.
fn scalar(scalar: &curve::Scalar) -> Scalar {
    // Below n by its type.
    Option::from(Scalar::from_repr(FieldBytes::from(*scalar.octets()))).unwrap_or(Scalar::ZERO)
}

/// The scalar val of `PWE = val * PT`: H(0^32, MAX(addresses) ||
/// MIN(addresses)) mod (r - 1) + 1, which is 1 to r - 1.
pub(super) fn token_multiplier(local: Eui48, peer: Eui48) -> Option<curve::Scalar> {
    let hash = hmac_sha256(&[0; 32], &[&max_min(local, peer)]);
    let value = crate::crypto::u256_of_octets(hash)
        .rem(&ORDER_MINUS_ONE)
        .wrapping_add(&U256::ONE);
    curve::Scalar::new(&crate::crypto::octets_of_u256(value))
}

/// The two values of the hash-to-element method's password token: HKDF of
/// the network's name and password, reduced modulo p.
pub(super) fn token_values(
    ssid: &[u8],
    password: &[u8],
    identifier: Option<&[u8]>,
) -> [FieldElement; 2] {
    let mut seed = hmac_sha256(ssid, &[password, identifier.unwrap_or(&[])]);
    let values = [
        &b"SAE Hash to Element u1 P1"[..],
        b"SAE Hash to Element u2 P2",
    ]
    .map(|label| {
        let mut value = [0_u8; H2E_PWD_VALUE_LEN];
        hkdf_expand(&seed, label, &mut value);
        // A remainder by p is below p.
        let reduced = reduce_wide(&value).unwrap_or(FieldElement::ZERO);
        value.zeroize();
        reduced
    });
    seed.zeroize();
    values
}

/// The simplified SWU map of `u`, up to its roots: two candidate x
/// coordinates and the right side of the curve's equation at each. One of
/// the two has a root.
///
/// SOURCE: IEEE Std 802.11-2020, 12.4.4.2.3 (Hash-to-curve generation of the
/// password element with ECC groups: the simplified SWU method).
#[derive(Zeroize, ZeroizeOnDrop)]
pub(super) struct Candidates {
    pub x1: FieldElement,
    pub gx1: FieldElement,
    pub x2: FieldElement,
    pub gx2: FieldElement,
}

/// The number the map inverts for `u`, z^2 u^4 + z u^2, and z u^2.
fn map_denominator(u: &FieldElement) -> (FieldElement, FieldElement) {
    let z = FieldElement::from_u64(SSWU_Z).neg();
    let t1 = z.multiply(&u.square());
    (t1.add(&t1.square()), t1)
}

/// What the map of `u` inverts.
pub(super) fn to_invert(u: &FieldElement) -> FieldElement {
    map_denominator(u).0
}

impl Candidates {
    /// The candidates of `u`, whose [`to_invert`] has the inverse `inverse`,
    /// zero for zero.
    pub fn new(u: &FieldElement, inverse: &FieldElement) -> Self {
        let (m, t1) = map_denominator(u);
        let regular = MINUS_B_OVER_A.multiply(&FieldElement::ONE.add(inverse));
        let x1 = FieldElement::conditional_select(&regular, &B_OVER_ZA, m.is_zero());
        let x2 = t1.multiply(&x1);
        Self {
            gx1: curve_rhs(&x1),
            gx2: curve_rhs(&x2),
            x1,
            x2,
        }
    }

    /// The coordinates of the map's point, by the candidate roots `y1` and
    /// `y2` of the two right sides.
    pub fn select(
        &self,
        u: &FieldElement,
        y1: &FieldElement,
        y2: &FieldElement,
    ) -> (FieldElement, FieldElement) {
        let first = is_root(y1, &self.gx1);
        let x = FieldElement::conditional_select(&self.x2, &self.x1, first);
        let y = FieldElement::conditional_select(y2, y1, first);
        (x, of_parity(&y, u.is_odd()))
    }
}

/// One round of hunting and pecking: a candidate x coordinate and what
/// decides whether it is one.
#[derive(Zeroize, ZeroizeOnDrop)]
pub(super) struct Round {
    pub x: FieldElement,
    /// The right side of the curve's equation at `x`.
    pub gx: FieldElement,
    /// 1 when the hashed value is below p, as the method asks.
    valid: u8,
    /// The parity of the round's seed, which the y coordinate takes.
    odd: u8,
}

impl Round {
    /// The round `counter` of `password` between the addresses `key`.
    pub fn new(key: &[u8; 12], password: &[u8], counter: u8) -> Self {
        let mut seed = hmac_sha256(key, &[password, &[counter]]);
        let mut value = [0_u8; SAE_PRIME_LEN];
        kdf_sha256(
            &seed,
            b"SAE Hunting and Pecking",
            &curve::PRIME,
            core::array::from_mut(&mut value),
        );
        let valid = FieldElement::from_bytes(&FieldBytes::from(value)).is_some();
        // A value from p on asks for its remainder's root all the same, and
        // is not taken.
        let x = field(&curve::FieldElement::reduced(&value));
        let [.., last] = seed;
        let round = Self {
            gx: curve_rhs(&x),
            x,
            valid: valid.unwrap_u8(),
            odd: last & 1,
        };
        seed.zeroize();
        value.zeroize();
        round
    }

    /// Whether the round found a point, whose y coordinate the second is.
    pub fn found(&self, root: &FieldElement) -> (Choice, FieldElement) {
        (
            Choice::from(self.valid) & is_root(root, &self.gx),
            of_parity(root, Choice::from(self.odd)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::CURVE_B;
    use super::*;

    #[test]
    fn the_map_s_constants_are_quotients_of_b() {
        let three = FieldElement::from_u64(3);
        assert_eq!(MINUS_B_OVER_A.multiply(&three), CURVE_B);
        assert_eq!(B_OVER_ZA.multiply(&FieldElement::from_u64(30)), CURVE_B);
    }

    /// A round finds a point by a root of its right side and a value below p,
    /// each alone not enough, and gives y the seed's parity.
    #[test]
    fn a_round_finds_a_point_by_its_value_and_its_root_together() {
        // The generator's x: its right side has a root.
        let x = field(curve::Point::GENERATOR.x());
        let root = field(curve::Point::GENERATOR.y());
        for (valid, odd, y, found) in [
            (1, 1, root, true),
            (1, 0, root, true),
            (0, 1, root, false),
            (1, 1, root.double(), false),
        ] {
            let round = Round {
                x,
                gx: curve_rhs(&x),
                valid,
                odd,
            };
            let (here, y) = round.found(&y);
            assert_eq!(bool::from(here), found);
            assert_eq!(y.is_odd().unwrap_u8(), odd);
        }
    }

    #[test]
    fn a_commit_s_scalar_is_neither_zero_nor_one() {
        let small = |value: u8| {
            let mut octets = [0; SAE_PRIME_LEN];
            octets[SAE_PRIME_LEN - 1] = value;
            octets
        };
        assert!(above_one(&small(0)).is_none());
        assert!(above_one(&small(1)).is_none());
        assert!(above_one(&small(2)).is_some());
        let mut high = small(1);
        high[0] = 1;
        assert!(above_one(&high).is_some());
        assert!(above_one(&curve::ORDER).is_none());
        // n - 1 and 1 are 0, and 2 more are 1.
        let mut last = curve::ORDER;
        last[SAE_PRIME_LEN - 1] -= 1;
        let last = above_one(&last).unwrap();
        let of = |value| curve::Scalar::new(&small(value)).unwrap();
        assert!(commit_scalar(&last, &of(1)).is_none());
        assert!(commit_scalar(&last, &of(2)).is_none());
        assert_eq!(commit_scalar(&last, &of(3)).unwrap().octets(), &small(2));
    }
}
