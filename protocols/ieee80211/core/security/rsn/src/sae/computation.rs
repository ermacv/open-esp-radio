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
//! and pecking is always [`MINIMUM_PWE_ITERATIONS`] rounds, each a hash and
//! the point of one x; the first point is kept without a branch
//! ([`Candidate::or`]) and read after the last of them. Only when none found a
//! point, a chance of about 2^-40 the method itself has, more rounds follow.

use oer_portable_crypto_contracts_engine::block::EngineStopped;
use oer_portable_crypto_contracts_engine::curve::{
    self, Add, Candidate, Check, Completion, Decompress, Multiply, Operation, Point, Request, Step,
};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::{RandomSource, draw};
use oer_protocols_ieee80211_wire::security::SaePwe;

use super::numbers::{Round, above_one, commit_scalar, token_multiplier};
use super::token::SaeNetworkToken;
use super::{
    Eui48, KeyseedSalt, MAXIMUM_PWE_ITERATIONS, MINIMUM_PWE_ITERATIONS, SAE_ELEMENT_LEN,
    SaeCommitValues, SaeError, SaeKeys, SaePassword, SaePasswordIdentifier, SaeUnread, Zeroize,
    max_min,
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

/// What a station's SAE stands on: the same, and the identifier of the password where the network has several.
///
/// An access point of ours has one password and no name for it, so a credential of its is without one by its type.
pub struct SaeStationCredential {
    /// Its token was derived with the identifier, where there is one.
    pub credential: SaeCredential,
    pub identifier: Option<SaePasswordIdentifier>,
}

/// That of a password without an identifier.
impl From<SaeCredential> for SaeStationCredential {
    fn from(credential: SaeCredential) -> Self {
        Self {
            credential,
            identifier: None,
        }
    }
}

impl SaeStationCredential {
    /// Whether `other` is the same credential for one network's name: the password and its identifier, of which the token is
    /// made.
    pub fn is(&self, other: &Self) -> bool {
        self.credential.password.is(&other.credential.password)
            && self
                .identifier
                .as_ref()
                .map(SaePasswordIdentifier::as_bytes)
                == other
                    .identifier
                    .as_ref()
                    .map(SaePasswordIdentifier::as_bytes)
    }

    /// A second zeroizing owner of the same credential.
    pub fn duplicate(&self) -> Self {
        Self {
            credential: self.credential.duplicate(),
            identifier: self
                .identifier
                .as_ref()
                .map(SaePasswordIdentifier::duplicate),
        }
    }
}

/// Why a computation ended without its result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeFailure {
    /// An engine stopped: neither peer's fault.
    EngineStopped(StoppedEngine),
    /// The peer's element is no point of the curve.
    PointOffCurve,
    /// The peer's element makes the shared secret infinity.
    InfiniteSecret,
    /// The password gave no element.
    NoPasswordElement,
    /// The random source gave no suitable number.
    NoRandom,
}

/// The engine that stopped under a computation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoppedEngine {
    Curve,
    Hash,
}

impl From<EngineStopped> for SaeFailure {
    /// The curve's: its answer is this or the operation's.
    fn from(EngineStopped: EngineStopped) -> Self {
        Self::EngineStopped(StoppedEngine::Curve)
    }
}

/// The end of a computation whose hash was not computed, whatever the engine calls its stop.
pub(super) fn hash_stopped<S>(_: S) -> SaeFailure {
    SaeFailure::EngineStopped(StoppedEngine::Hash)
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
    /// The scalar is outside 1 < scalar < r, or a coordinate is from p on, or the engine
    /// stopped.
    pub fn new<E: Engines>(
        values: SaeCommitValues,
        rejected: &[u8],
        engines: &mut E,
    ) -> Result<Self, SaeUnread> {
        let (x, y) = oer_protocols_ieee80211_wire::sae::element_coordinates(&values.element)
            .and_then(|(x, y)| Some((curve::FieldElement::new(x)?, curve::FieldElement::new(y)?)))
            .ok_or(SaeError::InvalidElement)?;
        Ok(Self {
            scalar: above_one(&values.scalar).ok_or(SaeError::InvalidScalar)?,
            element: Coordinates { x, y },
            salt: KeyseedSalt::of_rejected(rejected, engines)
                .map_err(|_| SaeUnread::EngineStopped)?,
        })
    }

    pub fn operation<A>(&self, by: &A) -> Operation<'_, A> {
        self.element.ask((), by).into_operation()
    }

    /// The check ended: the peer's Commit, its element a point, for the place that comes behind this one's.
    pub fn completed<A>(&self, completion: Completion<A>) -> Result<PeerCommit, SaeFailure> {
        Ok(PeerCommit {
            point: completion
                .answer(&self.element)?
                .ok_or(SaeFailure::PointOffCurve)?,
            salt: self.salt.duplicate(),
            scalar: self.scalar.duplicate(),
        })
    }
}

/// A peer's Commit that can be computed with.
pub(super) struct PeerCommit {
    salt: KeyseedSalt,
    scalar: curve::Scalar,
    point: Point,
}

impl PeerCommit {
    /// Another owner of the same, which erases itself too: for the place that comes behind this one's.
    pub fn duplicate(&self) -> Self {
        Self {
            salt: self.salt.duplicate(),
            scalar: self.scalar.duplicate(),
            point: self.point.duplicate(),
        }
    }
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
    /// Hunting and pecking: the point of the round's x.
    Hunting(Hunt),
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
    /// The first point of the rounds before, or none.
    found: Candidate,
}

impl Step for Hunt {
    type Kind = Decompress;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Decompress> {
        Request::decompress(by, &self.round.x, &self.round.y)
    }
}

impl Hunt {
    fn round<E: Engines>(
        key: &[u8; 12],
        password: &SaePassword,
        counter: u8,
        found: Candidate,
        engines: &mut E,
    ) -> Result<Self, SaeFailure> {
        Ok(Self {
            counter,
            round: Round::new(key, password.as_bytes(), counter, engines).map_err(hash_stopped)?,
            found,
        })
    }

    /// The round's x has the point `candidate`, or none: the password element, `None` as this is the next
    /// round, or a failure where there is none within the method's limit.
    fn completed<E: Engines>(
        &mut self,
        candidate: &Candidate,
        key: &[u8; 12],
        password: &SaePassword,
        engines: &mut E,
    ) -> Result<Option<Point>, SaeFailure> {
        self.found.or(candidate);
        // Read from the last of the rounds that always run on.
        if self.counter >= MINIMUM_PWE_ITERATIONS
            && let Some(point) = self.found.point()
        {
            return Ok(Some(point));
        }
        match self.counter.checked_add(1) {
            Some(next) if next <= MAXIMUM_PWE_ITERATIONS => {
                self.round =
                    Round::new(key, password.as_bytes(), next, engines).map_err(hash_stopped)?;
                self.counter = next;
                Ok(None)
            }
            Some(_) | None => Err(SaeFailure::NoPasswordElement),
        }
    }
}

impl ElementPart {
    /// The first operation of `method`.
    ///
    /// # Errors
    ///
    /// The hash engine stopped.
    pub fn new<E: Engines>(
        method: SaePwe,
        credential: &SaeCredential,
        local: Eui48,
        peer: Eui48,
        engines: &mut E,
    ) -> Result<Self, SaeFailure> {
        Ok(match method {
            SaePwe::HashToElement => Self::Token(TokenTimes(
                token_multiplier(local, peer, engines).map_err(hash_stopped)?,
            )),
            SaePwe::HuntingAndPecking => Self::Hunting(Hunt::round(
                &max_min(local, peer),
                &credential.password,
                1,
                Candidate::NONE,
                engines,
            )?),
        })
    }

    fn operation<'a, A>(&'a self, by: &A, credential: &'a SaeCredential) -> Operation<'a, A> {
        match self {
            Self::Token(times) => times.ask(&credential.token, by).into_operation(),
            Self::Hunting(hunt) => hunt.ask((), by).into_operation(),
        }
    }

    /// Its operation ended: the password element, or `None` as another one is owed.
    fn completed<A, E: Engines>(
        &mut self,
        completion: Completion<A>,
        credential: &SaeCredential,
        (local, peer): (Eui48, Eui48),
        engines: &mut E,
    ) -> Result<Option<Point>, SaeFailure> {
        match self {
            Self::Token(times) => Ok(Some(completion.answer(times)?)),
            Self::Hunting(hunt) => {
                let candidate = completion.answer(hunt)?;
                hunt.completed(
                    &candidate,
                    &max_min(local, peer),
                    &credential.password,
                    engines,
                )
            }
        }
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
    element: Point,
}

impl OwnCommit {
    /// What it says.
    pub fn values(&self) -> SaeCommitValues {
        commit_values(&self.scalar, &self.element)
    }

    /// Another owner of the same, which erases itself too: for the place that comes behind this one's.
    pub fn duplicate(&self) -> Self {
        Self {
            pwe: self.pwe.duplicate(),
            rand: self.rand.duplicate(),
            scalar: self.scalar.duplicate(),
            element: self.element.duplicate(),
        }
    }
}

impl OwnPart {
    pub fn operation<'a, A>(&'a self, by: &A, credential: &'a SaeCredential) -> Operation<'a, A> {
        match self {
            Self::Element(element) => element.operation(by, credential),
            Self::Mask(masking) => masking.ask((), by).into_operation(),
        }
    }

    /// Its operation ended: the Commit, or `None` as another one is owed. The random numbers are drawn once the
    /// password element is there.
    pub fn completed<A, E: Engines, R: RandomSource>(
        &mut self,
        completion: Completion<A>,
        credential: &SaeCredential,
        between: (Eui48, Eui48),
        (engines, random): (&mut E, &mut R),
    ) -> Result<Option<OwnCommit>, SaeFailure> {
        match self {
            Self::Element(element) => {
                if let Some(pwe) = element.completed(completion, credential, between, engines)? {
                    *self = Self::masked(pwe, random)?;
                }
                Ok(None)
            }
            Self::Mask(masking) => Ok(Some(OwnCommit {
                element: completion.answer(masking)?.negated(),
                pwe: masking.pwe.duplicate(),
                rand: masking.rand.duplicate(),
                scalar: masking.scalar.duplicate(),
            })),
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

    /// Its operation ended: the keys, or `None` as another one is owed.
    pub fn completed<A, E: Engines>(
        &mut self,
        completion: Completion<A>,
        Commits { own, peer }: Commits<'_>,
        engines: &mut E,
    ) -> Result<Option<SaeKeys>, SaeFailure> {
        *self = match self {
            Self::Product(step) => Self::Sum(PlusPeerElement(completion.answer(step)?)),
            Self::Sum(step) => Self::Secret(TimesOwnNumber(
                completion.answer(step)?.ok_or(SaeFailure::InfiniteSecret)?,
            )),
            Self::Secret(step) => {
                return SaeKeys::derive(
                    &peer.salt,
                    completion.answer(step)?.x().octets(),
                    (&own.scalar, &peer.scalar),
                    (own.values(), commit_values(&peer.scalar, &peer.point)),
                    engines,
                )
                .map(Some)
                .map_err(hash_stopped);
            }
        };
        Ok(None)
    }
}
