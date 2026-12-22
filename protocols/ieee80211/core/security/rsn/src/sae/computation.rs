//! SAE's computation as operations of a curve engine, one at a time.
//!
//! It is three parts that their owner puts in order: the peer's point
//! ([`Claimed`]), the own Commit ([`OwnPart`]) and the keys ([`KeysPart`]).
//! An access point has the peer's Commit first and checks its point before it
//! computes anything; a station makes its own Commit first. A part is a sum:
//! each variant is the operation that is next and holds what this one and the
//! later ones read.
//!
//! The number and the kind of the operations say nothing of the password.
//! Hash to element is one multiplication for the password element. Hunting
//! and pecking is always [`MINIMUM_PWE_ITERATIONS`] rounds of one power and
//! then a check; what a round found is kept by constant-time selection and
//! read after the last of them. Only when none found a point, a chance of
//! about 2^-40 the method itself has, more rounds follow.

use oer_portable_crypto::block::EngineStopped;
use oer_portable_crypto::curve::{
    self, Add, Check, Completion, Exponent, Multiply, Operation, Point, Power, Request, Step,
};
use oer_portable_crypto::random::{RandomSource, draw};
use oer_protocols_ieee80211_wire::security::SaePwe;

use super::arithmetic::{Round, above_one, commit_scalar, field, operand, token_multiplier};
use super::token::SaeNetworkToken;
use super::{
    Choice, ConditionallySelectable, Eui48, FieldElement, KeyseedSalt, MAXIMUM_PWE_ITERATIONS,
    MINIMUM_PWE_ITERATIONS, SAE_ELEMENT_LEN, SaeCommitValues, SaeError, SaeKeys, SaePassword,
    Zeroize, ZeroizeOnDrop, max_min,
};

/// How often the two random numbers of a Commit are drawn before the source
/// is taken for one that gives none: a draw is unsuitable once in 2^32.
///
/// SOURCE: ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
/// `components/wpa_supplicant/src/common/dragonfly.c`
/// (`dragonfly_generate_scalar`: 100 draws).
const DRAWS: u8 = 100;

/// What a network's SAE stands on: its password for hunting and pecking, and
/// its token for hash to element, which was derived once
/// ([`super::token::SaeTokenDerivation`]).
pub struct SaeCredential {
    pub password: SaePassword,
    pub token: SaeNetworkToken,
}

impl SaeCredential {
    /// A second zeroizing owner of the same credential, for the network that
    /// serves it.
    pub fn duplicate(&self) -> Self {
        Self {
            password: self.password.duplicate(),
            token: self.token.duplicate(),
        }
    }
}

/// Why a computation ended without its result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeFailure {
    /// The curve engine stopped: neither peer's fault.
    EngineStopped,
    /// The peer's element is no point of the curve.
    PointOffCurve,
    /// The peer's element makes the shared secret infinity.
    InfiniteSecret,
    /// The password gave no element.
    NoPasswordElement,
    /// The random source gave no suitable number.
    NoRandom,
}

impl From<EngineStopped> for SaeFailure {
    fn from(EngineStopped: EngineStopped) -> Self {
        Self::EngineStopped
    }
}

/// Whether an operation was handed out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Asking {
    Owed,
    Out,
}

impl Asking {
    /// Hand the owed operation out; `None` while it is out already.
    pub fn hand_out(&mut self) -> Option<()> {
        match self {
            Self::Owed => {
                *self = Self::Out;
                Some(())
            }
            Self::Out => None,
        }
    }
}

/// How a computation goes on.
pub enum Progress<P, T> {
    /// Another operation is next.
    Next(P),
    Done(T),
}

/// Two coordinates that a check says are a point's or not.
pub(super) struct Coordinates {
    pub x: curve::FieldElement,
    pub y: curve::FieldElement,
}

impl Step for Coordinates {
    type Kind = Check;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Check> {
        Request::check(by, &self.x, &self.y)
    }
}

/// A peer's Commit whose numbers are in their ranges and whose element is
/// still to be checked.
pub(super) struct Claimed {
    salt: KeyseedSalt,
    scalar: curve::Scalar,
    element: Coordinates,
}

impl Claimed {
    /// The Commit of `values`, which names the groups `rejected` before.
    ///
    /// # Errors
    ///
    /// The scalar is outside 1 < scalar < r, or a coordinate is from p on.
    pub fn new(values: SaeCommitValues, rejected: &[u8]) -> Result<Self, SaeError> {
        let (x, y) = oer_protocols_ieee80211_wire::sae::element_coordinates(&values.element)
            .and_then(|(x, y)| Some((curve::FieldElement::new(x)?, curve::FieldElement::new(y)?)))
            .ok_or(SaeError::InvalidElement)?;
        Ok(Self {
            scalar: above_one(&values.scalar).ok_or(SaeError::InvalidScalar)?,
            element: Coordinates { x, y },
            salt: KeyseedSalt::of_rejected(rejected),
        })
    }

    pub fn operation<A>(&self, by: &A) -> Operation<'_, A> {
        self.element.ask((), by).into_operation()
    }

    /// The check ended: the peer's Commit, its element a point.
    pub fn completed<A>(self, completion: Completion<A>) -> Result<PeerCommit, SaeFailure> {
        Ok(PeerCommit {
            point: completion
                .answer(&self.element)?
                .ok_or(SaeFailure::PointOffCurve)?,
            salt: self.salt,
            scalar: self.scalar,
        })
    }
}

/// A peer's Commit that can be computed with.
pub(super) struct PeerCommit {
    salt: KeyseedSalt,
    scalar: curve::Scalar,
    point: Point,
}

/// What a Commit of `scalar` and `element` says.
fn commit_values(scalar: &curve::Scalar, element: &Point) -> SaeCommitValues {
    let mut values = SaeCommitValues {
        scalar: *scalar.octets(),
        element: [0; SAE_ELEMENT_LEN],
    };
    for (target, source) in values
        .element
        .iter_mut()
        .zip(element.x().octets().iter().chain(element.y().octets()))
    {
        *target = *source;
    }
    values
}

/// The password element of one pair of addresses, being derived.
pub(super) enum ElementPart {
    /// Hash to element.
    Token(TokenTimes),
    /// Hunting and pecking: the root of the round's right side.
    Hunting(Hunt),
    /// It found coordinates: they are a point's.
    Hunted(Coordinates),
}

/// The network's token times this.
pub(super) struct TokenTimes(curve::Scalar);

impl Step for TokenTimes {
    type Kind = Multiply;
    type Lent<'a> = &'a SaeNetworkToken;

    fn ask<'a, A>(&'a self, token: &'a SaeNetworkToken, by: &A) -> Request<'a, A, Multiply> {
        Request::multiply(by, &self.0, token.point())
    }
}

/// Hunting and pecking in its round `counter`.
pub(super) struct Hunt {
    counter: u8,
    round: Round,
    /// The round's right side, as the engine takes it.
    base: curve::FieldElement,
    found: Found,
}

/// What the rounds until now found.
#[derive(Zeroize, ZeroizeOnDrop)]
struct Found {
    /// 1 once a round found a point.
    any: u8,
    x: FieldElement,
    y: FieldElement,
}

impl Step for Hunt {
    type Kind = Power;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Power> {
        Request::power(by, &self.base, Exponent::Root)
    }
}

impl Hunt {
    fn round(key: &[u8; 12], password: &SaePassword, counter: u8, found: Found) -> Self {
        let round = Round::new(key, password.as_bytes(), counter);
        Self {
            counter,
            base: operand(&round.gx),
            round,
            found,
        }
    }

    /// The round's power is `root`: the next round, the coordinates found, or
    /// none within the method's limit.
    fn completed(
        self,
        root: &FieldElement,
        key: &[u8; 12],
        password: &SaePassword,
    ) -> Result<ElementPart, SaeFailure> {
        let Self {
            counter,
            round,
            mut found,
            ..
        } = self;
        let (here, y) = round.found(root);
        let take = here & !Choice::from(found.any);
        found.x.conditional_assign(&round.x, take);
        found.y.conditional_assign(&y, take);
        found.any |= here.unwrap_u8();
        // Read from the last of the rounds that always run on.
        if counter >= MINIMUM_PWE_ITERATIONS && found.any == 1 {
            return Ok(ElementPart::Hunted(Coordinates {
                x: operand(&found.x),
                y: operand(&found.y),
            }));
        }
        match counter.checked_add(1) {
            Some(next) if next <= MAXIMUM_PWE_ITERATIONS => Ok(ElementPart::Hunting(Self::round(
                key, password, next, found,
            ))),
            Some(_) | None => Err(SaeFailure::NoPasswordElement),
        }
    }
}

impl ElementPart {
    pub fn new(
        method: SaePwe,
        credential: &SaeCredential,
        local: Eui48,
        peer: Eui48,
    ) -> Result<Self, SaeFailure> {
        match method {
            SaePwe::HashToElement => token_multiplier(local, peer)
                .map(|by| Self::Token(TokenTimes(by)))
                .ok_or(SaeFailure::NoPasswordElement),
            SaePwe::HuntingAndPecking => Ok(Self::Hunting(Hunt::round(
                &max_min(local, peer),
                &credential.password,
                1,
                Found {
                    any: 0,
                    x: FieldElement::ZERO,
                    y: FieldElement::ZERO,
                },
            ))),
        }
    }

    fn operation<'a, A>(&'a self, by: &A, credential: &'a SaeCredential) -> Operation<'a, A> {
        match self {
            Self::Token(times) => times.ask(&credential.token, by).into_operation(),
            Self::Hunting(hunt) => hunt.ask((), by).into_operation(),
            Self::Hunted(found) => found.ask((), by).into_operation(),
        }
    }

    fn completed<A>(
        self,
        completion: Completion<A>,
        credential: &SaeCredential,
        local: Eui48,
        peer: Eui48,
    ) -> Result<Progress<Self, Point>, SaeFailure> {
        Ok(match self {
            Self::Token(times) => Progress::Done(completion.answer(&times)?),
            Self::Hunting(hunt) => {
                let root = field(&completion.answer(&hunt)?);
                Progress::Next(hunt.completed(
                    &root,
                    &max_min(local, peer),
                    &credential.password,
                )?)
            }
            Self::Hunted(found) => Progress::Done(
                completion
                    .answer(&found)?
                    .ok_or(SaeFailure::NoPasswordElement)?,
            ),
        })
    }
}

/// The own Commit, being computed.
pub(super) enum OwnPart {
    Element(ElementPart),
    Mask(Masking),
}

/// The element: the password element times the mask.
pub(super) struct Masking {
    pwe: Point,
    rand: curve::Scalar,
    mask: curve::Scalar,
    scalar: curve::Scalar,
}

impl Step for Masking {
    type Kind = Multiply;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Multiply> {
        Request::multiply(by, &self.mask, &self.pwe)
    }
}

/// The own Commit and what the keys are computed with.
pub(super) struct OwnCommit {
    pwe: Point,
    rand: curve::Scalar,
    scalar: curve::Scalar,
    pub values: SaeCommitValues,
}

impl OwnPart {
    pub fn operation<'a, A>(&'a self, by: &A, credential: &'a SaeCredential) -> Operation<'a, A> {
        match self {
            Self::Element(element) => element.operation(by, credential),
            Self::Mask(masking) => masking.ask((), by).into_operation(),
        }
    }

    /// Its operation ended. The random numbers are drawn once the password
    /// element is there.
    pub fn completed<A, R: RandomSource>(
        self,
        completion: Completion<A>,
        credential: &SaeCredential,
        local: Eui48,
        peer: Eui48,
        random: &mut R,
    ) -> Result<Progress<Self, OwnCommit>, SaeFailure> {
        match self {
            Self::Element(element) => Ok(Progress::Next(
                match element.completed(completion, credential, local, peer)? {
                    Progress::Next(element) => Self::Element(element),
                    Progress::Done(pwe) => Self::masked(pwe, random)?,
                },
            )),
            Self::Mask(masking) => {
                let element = completion.answer(&masking)?.negated();
                let Masking {
                    pwe, rand, scalar, ..
                } = masking;
                let values = commit_values(&scalar, &element);
                Ok(Progress::Done(OwnCommit {
                    pwe,
                    rand,
                    scalar,
                    values,
                }))
            }
        }
    }

    /// The Commit's two random numbers for `pwe`.
    fn masked<R: RandomSource>(pwe: Point, random: &mut R) -> Result<Self, SaeFailure> {
        let mut number = || -> Result<Option<curve::Scalar>, SaeFailure> {
            let mut octets = draw(random).map_err(|_| SaeFailure::NoRandom)?;
            let number = above_one(&octets);
            octets.zeroize();
            Ok(number)
        };
        for _ in 0..DRAWS {
            if let (Some(rand), Some(mask)) = (number()?, number()?)
                && let Some(scalar) = commit_scalar(&rand, &mask)
            {
                return Ok(Self::Mask(Masking {
                    pwe,
                    rand,
                    mask,
                    scalar,
                }));
            }
        }
        Err(SaeFailure::NoRandom)
    }
}

/// The keys of two Commits, being computed.
pub(super) enum KeysPart {
    Product(PeerScalarTimes),
    Sum(PlusPeerElement),
    Secret(TimesOwnNumber),
}

/// The two Commits a step of the keys reads.
#[derive(Clone, Copy)]
pub(super) struct Commits<'a> {
    pub own: &'a OwnCommit,
    pub peer: &'a PeerCommit,
}

/// The password element times the peer's scalar.
pub(super) struct PeerScalarTimes;

impl Step for PeerScalarTimes {
    type Kind = Multiply;
    type Lent<'a> = Commits<'a>;

    fn ask<'a, A>(&'a self, commits: Commits<'a>, by: &A) -> Request<'a, A, Multiply> {
        Request::multiply(by, &commits.peer.scalar, &commits.own.pwe)
    }
}

/// And the peer's element.
pub(super) struct PlusPeerElement(Point);

impl Step for PlusPeerElement {
    type Kind = Add;
    type Lent<'a> = Commits<'a>;

    fn ask<'a, A>(&'a self, commits: Commits<'a>, by: &A) -> Request<'a, A, Add> {
        Request::add(by, &self.0, &commits.peer.point)
    }
}

/// Times the own random number: the shared secret.
pub(super) struct TimesOwnNumber(Point);

impl Step for TimesOwnNumber {
    type Kind = Multiply;
    type Lent<'a> = Commits<'a>;

    fn ask<'a, A>(&'a self, commits: Commits<'a>, by: &A) -> Request<'a, A, Multiply> {
        Request::multiply(by, &commits.own.rand, &self.0)
    }
}

impl KeysPart {
    /// The keys from their first operation.
    pub const fn new() -> Self {
        Self::Product(PeerScalarTimes)
    }

    pub fn operation<'a, A>(&'a self, by: &A, commits: Commits<'a>) -> Operation<'a, A> {
        match self {
            Self::Product(step) => step.ask(commits, by).into_operation(),
            Self::Sum(step) => step.ask(commits, by).into_operation(),
            Self::Secret(step) => step.ask(commits, by).into_operation(),
        }
    }

    pub fn completed<A>(
        self,
        completion: Completion<A>,
        Commits { own, peer }: Commits<'_>,
    ) -> Result<Progress<Self, SaeKeys>, SaeFailure> {
        Ok(match self {
            Self::Product(step) => {
                Progress::Next(Self::Sum(PlusPeerElement(completion.answer(&step)?)))
            }
            Self::Sum(step) => Progress::Next(Self::Secret(TimesOwnNumber(
                completion
                    .answer(&step)?
                    .ok_or(SaeFailure::InfiniteSecret)?,
            ))),
            Self::Secret(step) => Progress::Done(SaeKeys::derive(
                &peer.salt,
                completion.answer(&step)?.x().octets(),
                &own.scalar,
                &peer.scalar,
                own.values,
                commit_values(&peer.scalar, &peer.point),
            )),
        })
    }
}
