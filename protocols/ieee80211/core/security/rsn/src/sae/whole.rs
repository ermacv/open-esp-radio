//! SAE with whole points of the `p256` crate, inside one step: a peer for the
//! tests that shares no step of the product's computation, and so a second
//! opinion on it.

use crate::test_engine::{Unstopped, software};
use core::ops::{Mul, Neg};
use oer_portable_crypto_software_hash::SoftwareHash;

use oer_portable_crypto_contracts_engine::curve;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::sae::{SAE_ELEMENT_LEN, SAE_PRIME_LEN, SaeCommitValues};
use p256::{
    AffinePoint, FieldBytes, FieldElement, ProjectivePoint, Scalar,
    elliptic_curve::{
        Field, PrimeField,
        bigint::{Encoding, NonZero, U256, U384},
        group::Group,
        ops::Reduce,
        point::{AffineCoordinates, DecompressPoint},
        subtle::{Choice, ConditionallySelectable, ConstantTimeEq, CtOption},
    },
};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::{
    KeyseedSalt, MAXIMUM_PWE_ITERATIONS, MINIMUM_PWE_ITERATIONS, SaeKeys, hmac_sha256, kdf_sha256,
    max_min,
};

/// HKDF-Expand (RFC 5869, 2.3) of another implementation's HMAC.
fn hkdf_expand(prk: &[u8; 32], info: &[u8], output: &mut [u8]) {
    use hmac::Mac;
    let mut previous = std::vec::Vec::new();
    for (counter, block) in (1..=u8::MAX).zip(output.chunks_mut(32)) {
        let mut mac = <hmac::Hmac<sha2::Sha256> as Mac>::new_from_slice(prk).unwrap();
        for part in [&previous[..], info, &[counter]] {
            mac.update(part);
        }
        previous = mac.finalize().into_bytes().to_vec();
        block.copy_from_slice(&previous[..block.len()]);
    }
}

/// SSWU parameter Z of group 19.
const SSWU_Z: u64 = 10;
/// Octets of pwd-value in H2E: olen(p) + ceil(olen(p)/2).
const H2E_PWD_VALUE_LEN: usize = {
    if !SAE_PRIME_LEN.is_multiple_of(2) {
        panic!("group 19 field length must be even");
    }
    SAE_PRIME_LEN + SAE_PRIME_LEN / 2
};

const P256_ORDER: U256 =
    U256::from_be_hex("ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551");
// b represented in four base-2^64 limbs, evaluated entirely at compile time.
const CURVE_B: FieldElement = {
    let radix = FieldElement::from_u64(u64::MAX).add(&FieldElement::ONE);
    FieldElement::from_u64(0x5ac635d8aa3a93e7)
        .multiply(&radix)
        .add(&FieldElement::from_u64(0xb3ebbd55769886bc))
        .multiply(&radix)
        .add(&FieldElement::from_u64(0x651d06b0cc53b0f6))
        .multiply(&radix)
        .add(&FieldElement::from_u64(0x3bce3c3e27d2604b))
};
const WIDE_MODULUS: NonZero<U384> = {
    let value = U384::from_be_hex(
        "00000000000000000000000000000000ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
    );
    if value.bits_vartime() == 0 {
        panic!("the P-256 modulus must be nonzero");
    }
    NonZero::<U384>::const_new(value).0
};
const ORDER_MINUS_ONE: NonZero<U256> = {
    let value = P256_ORDER.wrapping_sub(&U256::ONE);
    if value.bits_vartime() == 0 {
        panic!("the P-256 order minus one must be nonzero");
    }
    NonZero::<U256>::const_new(value).0
};

/// x^3 - 3x + b.
pub fn curve_rhs(x: &FieldElement) -> FieldElement {
    let three = FieldElement::from_u64(3);
    x.square().multiply(x).sub(&three.multiply(x)).add(&CURVE_B)
}

/// u = value mod p for a 48-octet H2E value.
pub fn reduce_wide(value: &[u8; H2E_PWD_VALUE_LEN]) -> CtOption<FieldElement> {
    let reduced = U384::from_be_bytes(*value).rem(&WIDE_MODULUS).to_be_bytes();
    let mut low = [0; SAE_PRIME_LEN];
    for (target, source) in low.iter_mut().rev().zip(reduced.iter().rev()) {
        *target = *source;
    }
    FieldElement::from_bytes(&FieldBytes::from(low))
}

/// Why the computation has no result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WholeError {
    Crypto,
    NoPasswordElement,
    UnsuitableRandom,
    InvalidScalar,
    InvalidElement,
    Reflection,
    InfiniteSecret,
}

/// `scalar`, which is not zero, as the product names it.
pub fn engine_scalar(scalar: Scalar) -> curve::Scalar {
    curve::Scalar::new(&scalar.to_bytes().into()).unwrap()
}

/// A password element: the generator both peers mask their commits with.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaePasswordElement(pub ProjectivePoint);

/// The H2E password token of one SSID, password and optional identifier.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaePasswordToken(pub ProjectivePoint);

/// Validate coordinates without SEC1's tag parser or any secret-dependent branch.
pub fn point(x: &FieldElement, y: &FieldElement) -> CtOption<ProjectivePoint> {
    AffinePoint::decompress(&x.to_bytes(), y.is_odd()).and_then(|point| {
        CtOption::new(
            ProjectivePoint::from(point),
            y.square().ct_eq(&curve_rhs(x)),
        )
    })
}

impl SaePasswordElement {
    /// Hunting and pecking: hash the password with a counter until the value
    /// is the x coordinate of a curve point, always running at least 40
    /// iterations. The last bit of the successful seed selects y.
    pub fn hunting_and_pecking(
        password: &[u8],
        local: Eui48,
        peer: Eui48,
    ) -> Result<Self, WholeError> {
        let key = max_min(local, peer);
        let prime = curve::PRIME;
        let mut found = Choice::from(0);
        let mut x_bytes = [0_u8; SAE_PRIME_LEN];
        let mut seed_odd = Choice::from(0);
        for counter in 1..=MAXIMUM_PWE_ITERATIONS {
            let mut seed = hmac_sha256(&key, &[password, &[counter]], &mut SoftwareHash).done();
            let mut value = [0_u8; SAE_PRIME_LEN];
            kdf_sha256(
                &seed,
                b"SAE Hunting and Pecking",
                &prime,
                core::array::from_mut(&mut value),
                &mut SoftwareHash,
            )
            .done();
            let candidate = FieldElement::from_bytes(&FieldBytes::from(value));
            let on_curve = candidate.is_some()
                & candidate
                    .map(|x| curve_rhs(&x).sqrt().is_some())
                    .unwrap_or(Choice::from(0));
            let take = on_curve & !found;
            for (stored, byte) in x_bytes.iter_mut().zip(value) {
                stored.conditional_assign(&byte, take);
            }
            let [.., last_seed] = seed;
            seed_odd.conditional_assign(&Choice::from(last_seed & 1), take);
            found |= on_curve;
            seed.zeroize();
            value.zeroize();
            if counter >= MINIMUM_PWE_ITERATIONS && bool::from(found) {
                break;
            }
        }
        if !bool::from(found) {
            return Err(WholeError::NoPasswordElement);
        }
        let x = FieldElement::from_bytes(&FieldBytes::from(x_bytes));
        x_bytes.zeroize();
        let point = x.and_then(|x| {
            curve_rhs(&x).sqrt().and_then(|y| {
                let y = FieldElement::conditional_select(&y.neg(), &y, y.is_odd().ct_eq(&seed_odd));
                point(&x, &y)
            })
        });
        Option::<ProjectivePoint>::from(point)
            .map(Self)
            .ok_or(WholeError::Crypto)
    }
}

/// Simplified SWU. Invalid intermediate values retain their validity bit;
/// both candidate coordinates are always evaluated and selected in constant time.
pub fn sswu(u: &FieldElement) -> CtOption<ProjectivePoint> {
    let z = FieldElement::ZERO.sub(&FieldElement::from_u64(SSWU_Z));
    let a = FieldElement::ZERO.sub(&FieldElement::from_u64(3));
    let b = CURVE_B;
    let t1 = z.multiply(&u.square());
    let m = t1.add(&t1.square());
    // SSWU defines inv0(0) = 0; exceptional is selected for this case below.
    let t = m.invert().unwrap_or(FieldElement::ZERO);
    z.multiply(&a).invert().and_then(|slope| {
        a.invert().and_then(|inverse| {
            let exceptional = b.multiply(&slope);
            let regular = FieldElement::ZERO
                .sub(&b)
                .multiply(&inverse)
                .multiply(&FieldElement::ONE.add(&t));
            let x1 = FieldElement::conditional_select(&regular, &exceptional, m.is_zero());
            let gx1 = curve_rhs(&x1);
            let x2 = t1.multiply(&x1);
            let gx2 = curve_rhs(&x2);
            let gx1_square = gx1.sqrt().is_some();
            let v = FieldElement::conditional_select(&gx2, &gx1, gx1_square);
            let x = FieldElement::conditional_select(&x2, &x1, gx1_square);
            v.sqrt().and_then(|y| {
                let y =
                    FieldElement::conditional_select(&y.neg(), &y, u.is_odd().ct_eq(&y.is_odd()));
                point(&x, &y)
            })
        })
    })
}

impl SaePasswordToken {
    /// PT = SSWU(u1) + SSWU(u2) with u1, u2 expanded from
    /// HKDF-Extract(ssid, password [|| identifier]).
    pub fn derive(
        ssid: &[u8],
        password: &[u8],
        identifier: Option<&[u8]>,
    ) -> Result<Self, WholeError> {
        Self::derive_with_map(ssid, password, identifier, sswu)
    }

    pub fn derive_with_map(
        ssid: &[u8],
        password: &[u8],
        identifier: Option<&[u8]>,
        mut map: impl FnMut(&FieldElement) -> CtOption<ProjectivePoint>,
    ) -> Result<Self, WholeError> {
        let mut seed = hmac_sha256(
            ssid,
            &[password, identifier.unwrap_or(&[])],
            &mut SoftwareHash,
        )
        .done();
        let mut element = |label: &[u8]| {
            let mut value = [0_u8; H2E_PWD_VALUE_LEN];
            hkdf_expand(&seed, label, &mut value);
            let u = reduce_wide(&value);
            value.zeroize();
            u.and_then(|u| map(&u))
        };
        let first = element(b"SAE Hash to Element u1 P1");
        let second = element(b"SAE Hash to Element u2 P2");
        let token = first.and_then(|first| second.map(|second| core::ops::Add::add(first, second)));
        seed.zeroize();
        Option::<ProjectivePoint>::from(token)
            .map(Self)
            .ok_or(WholeError::Crypto)
    }

    /// PWE = val * PT, val = H(0^32, MAX(addresses) || MIN(addresses))
    /// mod (r - 1) + 1.
    pub fn password_element(&self, local: Eui48, peer: Eui48) -> SaePasswordElement {
        let hash = hmac_sha256(&[0; 32], &[&max_min(local, peer)], &mut SoftwareHash).done();

        let value = U256::from_be_bytes(hash)
            .rem(&ORDER_MINUS_ONE)
            .wrapping_add(&U256::ONE);
        SaePasswordElement(self.0.mul(<Scalar as Reduce<U256>>::reduce(value)))
    }
}

pub fn scalar_from(bytes: &[u8; SAE_PRIME_LEN]) -> Option<Scalar> {
    Option::from(Scalar::from_repr(FieldBytes::from(*bytes)))
}

pub fn element_bytes(element: &AffinePoint) -> Result<[u8; SAE_ELEMENT_LEN], WholeError> {
    let x = FieldElement::from_bytes(&element.x());
    let coordinates = x.and_then(|x| {
        curve_rhs(&x).sqrt().map(|y| {
            let y = FieldElement::conditional_select(
                &y.neg(),
                &y,
                element.y_is_odd().ct_eq(&y.is_odd()),
            );
            let mut bytes = [0; SAE_ELEMENT_LEN];
            for (target, source) in bytes
                .iter_mut()
                .zip(x.to_bytes().iter().chain(y.to_bytes().iter()))
            {
                *target = *source;
            }
            bytes
        })
    });
    if bool::from(element.is_identity()) {
        return Err(WholeError::InfiniteSecret);
    }
    Option::<[u8; SAE_ELEMENT_LEN]>::from(coordinates).ok_or(WholeError::Crypto)
}

pub fn peer_element(element: &[u8; SAE_ELEMENT_LEN]) -> Option<AffinePoint> {
    let (x, y) = oer_protocols_ieee80211_wire::sae::element_coordinates(element)?;
    let x = FieldElement::from_bytes(&FieldBytes::from(*x));
    let y = FieldElement::from_bytes(&FieldBytes::from(*y));
    Option::<ProjectivePoint>::from(x.and_then(|x| y.and_then(|y| point(&x, &y))))
        .map(|point| point.to_affine())
}

/// This station's commit and the secrets behind it.
#[derive(ZeroizeOnDrop)]
pub struct SaeCommit {
    #[zeroize(skip)]
    pub pwe: SaePasswordElement,
    pub rand: Scalar,
    pub own_scalar: Scalar,
    #[zeroize(skip)]
    pub own: SaeCommitValues,
}

/// One of the two random numbers of a commit, `rand` or `mask` (IEEE Std
/// 802.11-2024, 12.4.5.3), owned until the commit takes it: erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SaeCommitSecret(pub [u8; SAE_PRIME_LEN]);

impl SaeCommitSecret {
    /// A secret of the given octets, drawn by the caller.
    pub const fn new(octets: [u8; SAE_PRIME_LEN]) -> Self {
        Self(octets)
    }

    /// The octets, for a random source to draw into in place.
    pub const fn octets_mut(&mut self) -> &mut [u8; SAE_PRIME_LEN] {
        &mut self.0
    }
}

impl SaeCommit {
    /// Commit with `rand` and `mask`, each drawn uniformly from [2, r - 1]
    /// by the caller; the scalar (rand + mask) mod r must exceed 1.
    pub fn new(
        pwe: &SaePasswordElement,
        rand: &SaeCommitSecret,
        mask: &SaeCommitSecret,
    ) -> Result<Self, WholeError> {
        let (Some(rand_scalar), Some(mask_scalar)) = (scalar_from(&rand.0), scalar_from(&mask.0))
        else {
            return Err(WholeError::UnsuitableRandom);
        };
        if bool::from(rand_scalar.is_zero() | rand_scalar.ct_eq(&Scalar::ONE))
            || bool::from(mask_scalar.is_zero() | mask_scalar.ct_eq(&Scalar::ONE))
        {
            return Err(WholeError::UnsuitableRandom);
        }
        let scalar = core::ops::Add::add(rand_scalar, mask_scalar);
        if bool::from(scalar.is_zero() | scalar.ct_eq(&Scalar::ONE)) {
            return Err(WholeError::UnsuitableRandom);
        }
        let element = pwe.0.mul(mask_scalar).neg().to_affine();
        Ok(Self {
            pwe: SaePasswordElement(pwe.0),
            rand: rand_scalar,
            own_scalar: scalar,
            own: SaeCommitValues {
                scalar: scalar.to_bytes().into(),
                element: element_bytes(&element)?,
            },
        })
    }

    pub const fn values(&self) -> SaeCommitValues {
        self.own
    }

    /// Process the peer's commit and derive KCK, PMK and PMKID with the
    /// keyseed salt of hunting and pecking or H2E without rejected groups:
    /// zeros.
    pub fn process(&self, peer: SaeCommitValues) -> Result<SaeKeys, WholeError> {
        self.process_with(peer, KeyseedSalt([0; 64]))
    }

    /// The same of an exchange in which a peer names the `groups` that were rejected before: they are the salt, padded
    /// to the block of the HMAC, or their digest where they are longer (RFC 2104, 2).
    pub fn process_behind(
        &self,
        peer: SaeCommitValues,
        groups: &[u8],
    ) -> Result<SaeKeys, WholeError> {
        use sha2::Digest;
        let mut salt = [0; 64];
        if groups.len() > salt.len() {
            salt[..32].copy_from_slice(&sha2::Sha256::digest(groups));
        } else {
            salt[..groups.len()].copy_from_slice(groups);
        }
        self.process_with(peer, KeyseedSalt(salt))
    }

    fn process_with(
        &self,
        peer: SaeCommitValues,
        salt: KeyseedSalt,
    ) -> Result<SaeKeys, WholeError> {
        let peer_scalar = scalar_from(&peer.scalar).ok_or(WholeError::InvalidScalar)?;
        if bool::from(peer_scalar.is_zero() | peer_scalar.ct_eq(&Scalar::ONE)) {
            return Err(WholeError::InvalidScalar);
        }
        let peer_element = peer_element(&peer.element).ok_or(WholeError::InvalidElement)?;
        if peer == self.own {
            return Err(WholeError::Reflection);
        }
        let rand = self.rand;
        let shared = core::ops::Add::add(
            self.pwe.0.mul(peer_scalar),
            ProjectivePoint::from(peer_element),
        )
        .mul(rand);
        if bool::from(shared.is_identity()) {
            return Err(WholeError::InfiniteSecret);
        }
        let mut k: [u8; SAE_PRIME_LEN] = shared.to_affine().x().into();
        let keys = SaeKeys::derive(
            &salt,
            &k,
            (&engine_scalar(self.own_scalar), &engine_scalar(peer_scalar)),
            (self.own, peer),
            &mut software(),
        )
        .done();
        k.zeroize();
        Ok(keys)
    }
}

impl core::fmt::Debug for SaePasswordElement {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("SaePasswordElement(<redacted>)")
    }
}

impl core::fmt::Debug for SaePasswordToken {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("SaePasswordToken(<redacted>)")
    }
}
