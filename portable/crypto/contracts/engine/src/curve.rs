//! Operations on the curve P-256 as requests and their completions: what a
//! protocol asks and what an engine, a hardware block or software, answers.
//!
//! One operation takes longer than a step may hold its task, so it is no
//! function over a lent engine as [`crate::block`]'s are. A core gives an
//! [`Operation`], whose operands are lent for its start alone; the engine
//! copies them, erases its copy at the end, and the [`Completion`] enters a
//! later step of the core.
//!
//! # Who asked what
//!
//! A core that computes has a type of its own for that, an *asker* `A`, and
//! asks with a value of it that nobody else can make. The operation carries
//! the one maker of its completion ([`Asked`]): typed by the asker and by the
//! kind of the operation, not copied, and spent by the answer or by the
//! engine's stop. A completion has no other constructor. So neither an engine
//! nor what carries a completion can bring one of another asker's type, or one
//! that nobody asked for.
//!
//! # What an answer is
//!
//! A completion says no kind. It holds what an engine's memories hold after
//! any operation, two numbers and a verdict, and nobody reads them there. The
//! state of a core in which an operation is out is a type of its own, a
//! [`Step`]: it asks for operations of one [`Kind`], and its completion is
//! read by it, as that kind's answer ([`Completion::answer`]). A step that
//! asks for one kind and reads another does not compile, and there is no
//! answer "of another kind" to handle:
//!
//! ```compile_fail,E0308
//! use oer_portable_crypto_contracts_engine::block::EngineStopped;
//! use oer_portable_crypto_contracts_engine::curve::{Add, Completion, Point, Request, Step};
//! struct Twice(Point);
//! impl Step for Twice {
//!     type Kind = Add;
//!     type Lent<'a> = ();
//!     fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Add> {
//!         Request::add(by, &self.0, &self.0)
//!     }
//! }
//! fn read<A>(twice: &Twice, completion: Completion<A>) -> Result<Point, EngineStopped> {
//!     completion.answer(twice)
//! }
//! ```
//!
//! What stays an argument and is no type: that the completion is of *this*
//! step. The type names the asker's kind, not one value of it: two
//! computations of one type at a time, two networks' password tokens for one,
//! could be given each other's completions, and a wrong answer passes, read
//! as a number of the step's own kind. What holds is **one computation of an
//! asker's type at a time**, with one operation out, and the composition keeps
//! it: it has one value of an access point's exchanges, and it begins a second
//! derivation of a token once the first one ended and nothing of it is out.
//!
//! # One operation at a time is an asker's promise, not the engine's
//!
//! An asker has at most one operation out: that makes a completion the
//! completion of what it waits for. An engine has several askers: an access
//! point's exchanges, a network's password token, a station. Who shares it,
//! and in what order it serves them, is its owner's; one asker's wait for
//! another is then one operation of the other's. An operation that crosses to an owner in another task
//! takes copies of its operands along ([`Question`]).
//!
//! # What the types carry
//!
//! A [`Scalar`] is 1 to n - 1 and a [`Point`] is on the curve and is not
//! infinity. The group has a prime order, so their product is a point, and no
//! caller asks whether it is. "Not on the curve" is an answer about the data;
//! [`EngineStopped`] is the engine's one refusal, and it carries nothing.
//!
//! A [`Candidate`] is a point or none and does not say which: whether a
//! secret names a point is itself a secret until its protocol says it may be
//! read ([`Candidate::point`]).
//!
//! # Two operations that are procedures
//!
//! A product, a sum and a check are an engine's own. A map
//! ([`Operation::Map`]) and a point of an x ([`Operation::Decompress`]) are
//! some hundred multiplications modulo p, written once in [`procedure`] over
//! an engine's one multiplication. Only they make those two answers.

use core::marker::PhantomData;

use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::block::EngineStopped;

pub mod procedure;
mod question;

pub use question::{Question, Relayed};

/// Octets of a scalar and of a coordinate.
pub const LEN: usize = 32;

/// Octets of a value that is mapped to a point: half as many again as a
/// coordinate's, so that its remainder modulo p is as good as uniform.
///
/// SOURCE: IEEE Std 802.11-2024, 12.4.4.2.3 (pwd-value: olen(p) +
/// ceil(olen(p) / 2) octets).
pub const MAP_LEN: usize = LEN + LEN / 2;

/// The curve's prime p, most significant octet first.
///
/// SOURCE: NIST SP 800-186, 3.2.1.3 (P-256).
pub const PRIME: [u8; LEN] = [
    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
];

/// The order n of the curve's group, most significant octet first.
///
/// SOURCE: NIST SP 800-186, 3.2.1.3 (P-256).
pub const ORDER: [u8; LEN] = [
    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9, 0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
];

/// n - 1.
const ORDER_LESS_ONE: [u8; LEN] = {
    let mut less = ORDER;
    let [.., last] = &mut less;
    // n is odd.
    *last ^= 1;
    less
};

/// One.
const ONE: [u8; LEN] = {
    let mut one = [0; LEN];
    one[LEN - 1] = 1;
    one
};

/// `minuend - subtrahend` modulo 2^256 and the borrow, 0 or 1, by the same
/// steps for every value.
fn subtract(minuend: &[u8; LEN], subtrahend: &[u8; LEN]) -> ([u8; LEN], u8) {
    let mut difference = [0; LEN];
    let mut borrow = 0;
    for ((octet, minuend), subtrahend) in difference.iter_mut().zip(minuend).zip(subtrahend).rev() {
        let (value, first) = minuend.overflowing_sub(*subtrahend);
        let (value, second) = value.overflowing_sub(borrow);
        *octet = value;
        // At most one of the two: a first borrow leaves at least one.
        borrow = u8::from(first) | u8::from(second);
    }
    (difference, borrow)
}

/// Whether `value` is below `bound`.
fn below(value: &[u8; LEN], bound: &[u8; LEN]) -> bool {
    let (mut difference, borrow) = subtract(value, bound);
    difference.zeroize();
    core::hint::black_box(borrow) == 1
}

/// Whether the number of `octets` is below p, for a choice by masks.
fn below_prime(octets: &[u8; LEN]) -> Mask {
    let (mut difference, borrow) = subtract(octets, &PRIME);
    difference.zeroize();
    Mask::of_bit(borrow)
}

/// `first + second` modulo 2^256 and the carry, 0 or 1, by the same steps for
/// every value.
fn sum(first: &[u8; LEN], second: &[u8; LEN]) -> ([u8; LEN], u8) {
    let mut sum = [0; LEN];
    let mut carry = 0;
    for ((octet, first), second) in sum.iter_mut().zip(first).zip(second).rev() {
        let (value, once) = first.overflowing_add(*second);
        let (value, twice) = value.overflowing_add(carry);
        *octet = value;
        // At most one of the two: a first carry leaves at most 254.
        carry = u8::from(once) | u8::from(twice);
    }
    (sum, carry)
}

/// A choice that no branch is made by: every bit of the octet is set for
/// yes, and none for no.
#[derive(Clone, Copy, Zeroize)]
struct Mask(u8);

impl Mask {
    const NO: Self = Self(0);
    const YES: Self = Self(u8::MAX);

    /// Yes for the bit 1, no for 0: the lowest of `bit`.
    fn of_bit(bit: u8) -> Self {
        Self(core::hint::black_box(0_u8.wrapping_sub(bit & 1)))
    }

    /// Whether `first` is `second`.
    fn equal(first: &[u8; LEN], second: &[u8; LEN]) -> Self {
        let differ = first
            .iter()
            .zip(second)
            .fold(0, |differ, (first, second)| differ | (first ^ second));
        // Zero alone borrows.
        let (_, equal) = core::hint::black_box(differ).overflowing_sub(1);
        Self::of_bit(u8::from(equal))
    }

    const fn not(self) -> Self {
        Self(!self.0)
    }

    const fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// `value` becomes `other` for yes and stays for no.
    fn assign(self, value: &mut [u8; LEN], other: &[u8; LEN]) {
        for (octet, other) in value.iter_mut().zip(other) {
            *octet = (*octet & !self.0) | (other & self.0);
        }
    }

    /// The choice itself, for the one place that may branch by it.
    fn is_yes(self) -> bool {
        core::hint::black_box(self.0) != 0
    }
}

/// The number of `value` and the `carry` above it less `modulus` once, when
/// it is not below: the remainder of a number below twice the modulus.
fn less_once(mut value: [u8; LEN], carry: u8, modulus: &[u8; LEN]) -> [u8; LEN] {
    let (mut less, borrow) = subtract(&value, modulus);
    // Below the modulus: a borrow that no carry covers.
    Mask::of_bit(borrow & !carry).assign(&mut less, &value);
    value.zeroize();
    less
}

/// `first + second` modulo `modulus`, which both are below.
fn sum_modulo(first: &[u8; LEN], second: &[u8; LEN], modulus: &[u8; LEN]) -> [u8; LEN] {
    let (sum, carry) = sum(first, second);
    less_once(sum, carry, modulus)
}

/// The sum modulo n of the numbers of two scalars that were let go, below n each: by the same steps for every two.
#[must_use]
pub fn sum_of_numbers(one: &[u8; LEN], other: &[u8; LEN]) -> [u8; LEN] {
    sum_modulo(one, other, &ORDER)
}

/// A scalar of the curve's group: 1 to n - 1. Erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Scalar([u8; LEN]);

impl Scalar {
    /// The scalar of `octets`, most significant first; `None` for zero and
    /// from n on.
    pub fn new(octets: &[u8; LEN]) -> Option<Self> {
        let zero = octets.iter().fold(0, |all, octet| all | octet) == 0;
        (!zero && below(octets, &ORDER)).then_some(Self(*octets))
    }

    /// The scalar of the hash `octets`: its number modulo n - 1, and one. By
    /// the same steps for every hash: 2^256 is below 2 (n - 1).
    pub fn of_hash(octets: &[u8; LEN]) -> Self {
        let mut rest = less_once(*octets, 0, &ORDER_LESS_ONE);
        // At most n - 1: below n, so nothing is taken off.
        let scalar = Self(sum_modulo(&rest, &ONE, &ORDER));
        rest.zeroize();
        scalar
    }

    /// The number `self + other` modulo n, which may be zero and so is no
    /// scalar yet: by the same steps for every two.
    pub fn sum(&self, other: &Self) -> [u8; LEN] {
        sum_modulo(&self.0, &other.0, &ORDER)
    }

    /// Its octets, most significant first.
    pub const fn octets(&self) -> &[u8; LEN] {
        &self.0
    }

    /// Another owner of the same scalar, which erases itself too.
    #[must_use]
    pub const fn duplicate(&self) -> Self {
        Self(self.0)
    }
}

/// An element of the field of the curve's prime: a number below p. Erased on
/// drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct FieldElement([u8; LEN]);

impl FieldElement {
    /// Zero: what an engine's memory holds where it answers nothing.
    const ZERO: Self = Self([0; LEN]);

    /// The element of `octets`, most significant first; `None` from p on.
    pub fn new(octets: &[u8; LEN]) -> Option<Self> {
        below(octets, &PRIME).then_some(Self(*octets))
    }

    /// The element that the number of `octets` is modulo p, by the same steps
    /// for every number: each is below 2 p.
    pub fn reduced(octets: &[u8; LEN]) -> Self {
        Self(less_once(*octets, 0, &PRIME))
    }

    /// `self + other` modulo p.
    fn plus(&self, other: &Self) -> Self {
        Self(sum_modulo(&self.0, &other.0, &PRIME))
    }

    /// `self - other` modulo p.
    fn minus(&self, other: &Self) -> Self {
        let (mut difference, borrow) = subtract(&self.0, &other.0);
        // Under zero the prime is added, whose carry the borrow takes back.
        let (mut above, _) = sum(&difference, &PRIME);
        Mask::of_bit(borrow).assign(&mut difference, &above);
        above.zeroize();
        Self(difference)
    }

    /// The least significant bit: 1 for an odd number.
    const fn parity(&self) -> u8 {
        let [.., last] = &self.0;
        *last & 1
    }

    /// Whether it is `other`.
    fn is(&self, other: &Self) -> Mask {
        Mask::equal(&self.0, &other.0)
    }

    /// It becomes `other` for yes.
    fn become_if(&mut self, choice: Mask, other: &Self) {
        choice.assign(&mut self.0, &other.0);
    }

    /// Of itself and its opposite the one of the parity `parity`. For zero
    /// they are one.
    fn take_parity(&mut self, parity: u8) {
        let opposite = Self::ZERO.minus(self);
        self.become_if(Mask::of_bit(self.parity() ^ parity), &opposite);
    }

    /// Its octets, most significant first.
    pub const fn octets(&self) -> &[u8; LEN] {
        &self.0
    }

    /// Another owner of the same element.
    const fn duplicate(&self) -> Self {
        Self(self.0)
    }
}

/// A point of the curve that is not infinity: only an engine's answer makes
/// one. Erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Point {
    x: FieldElement,
    y: FieldElement,
}

impl Point {
    /// The generator of the group.
    ///
    /// SOURCE: NIST SP 800-186, 3.2.1.3 (P-256: G).
    #[cfg(any(test, feature = "test-support"))]
    pub const GENERATOR: Self = Self {
        x: FieldElement([
            0x6b, 0x17, 0xd1, 0xf2, 0xe1, 0x2c, 0x42, 0x47, 0xf8, 0xbc, 0xe6, 0xe5, 0x63, 0xa4,
            0x40, 0xf2, 0x77, 0x03, 0x7d, 0x81, 0x2d, 0xeb, 0x33, 0xa0, 0xf4, 0xa1, 0x39, 0x45,
            0xd8, 0x98, 0xc2, 0x96,
        ]),
        y: FieldElement([
            0x4f, 0xe3, 0x42, 0xe2, 0xfe, 0x1a, 0x7f, 0x9b, 0x8e, 0xe7, 0xeb, 0x4a, 0x7c, 0x0f,
            0x9e, 0x16, 0x2b, 0xce, 0x33, 0x57, 0x6b, 0x31, 0x5e, 0xce, 0xcb, 0xb6, 0x40, 0x68,
            0x37, 0xbf, 0x51, 0xf5,
        ]),
    };

    pub const fn x(&self) -> &FieldElement {
        &self.x
    }

    pub const fn y(&self) -> &FieldElement {
        &self.y
    }

    /// The point whose sum with this one is infinity: the same x and p - y,
    /// which is below p, as no point of the curve has a y of zero.
    #[must_use]
    pub fn negated(&self) -> Self {
        Self {
            x: self.x.duplicate(),
            y: FieldElement::ZERO.minus(&self.y),
        }
    }

    /// Another owner of the same point.
    #[must_use]
    pub const fn duplicate(&self) -> Self {
        Self {
            x: self.x.duplicate(),
            y: self.y.duplicate(),
        }
    }
}

/// The parity of a y coordinate, which tells the two points of an x apart.
/// It says nothing of itself: it may be a bit of a secret. Erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Parity(u8);

impl Parity {
    /// The parity of the number whose octets, most significant first, are
    /// `octets`: its last bit.
    pub const fn of(octets: &[u8; LEN]) -> Self {
        let [.., last] = octets;
        Self(*last & 1)
    }
}

/// A point, or none, which only [`Self::point`] says. Its other operation
/// takes the same steps for either. Erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Candidate {
    x: FieldElement,
    y: FieldElement,
    /// Whether the two are a point's.
    is_point: Mask,
}

impl Candidate {
    /// No point.
    pub const NONE: Self = Self {
        x: FieldElement::ZERO,
        y: FieldElement::ZERO,
        is_point: Mask::NO,
    };

    /// It becomes `later` if it is no point: of several, one after another,
    /// it keeps the first point.
    pub fn or(&mut self, later: &Self) {
        let take = self.is_point.not();
        self.x.become_if(take, &later.x);
        self.y.become_if(take, &later.y);
        self.is_point = self.is_point.or(later.is_point);
    }

    /// The point, or that it is none. This branches: a protocol asks it where
    /// it may say so.
    pub fn point(&self) -> Option<Point> {
        self.is_point.is_yes().then(|| Point {
            x: self.x.duplicate(),
            y: self.y.duplicate(),
        })
    }
}

/// The one maker of an operation's completion: of the asker `A`'s operation
/// of the kind `O`. An engine keeps it while it computes.
///
/// It is spent by its use:
///
/// ```compile_fail,E0382
/// use oer_portable_crypto_contracts_engine::{block::EngineStopped, curve::{Asked, Multiply}};
/// fn twice<A>(asked: Asked<A, Multiply>) {
///     let _first = asked.stopped(EngineStopped);
///     let _second = asked.stopped(EngineStopped);
/// }
/// ```
///
/// and answers its own kind alone:
///
/// ```compile_fail,E0599
/// use oer_portable_crypto_contracts_engine::curve::{Asked, FieldElement, Multiply};
/// fn wrong<A>(asked: Asked<A, Multiply>, x: FieldElement, y: FieldElement) {
///     let _completion = asked.sum(Some((x, y)));
/// }
/// ```
#[must_use = "answer the operation, or its asker waits for ever"]
pub struct Asked<A, O> {
    of: O,
    asker: PhantomData<fn() -> A>,
}

/// The kind of [`Operation::Multiply`].
pub struct Multiply(());

/// The kind of [`Operation::Check`]: the coordinates it is about, erased on
/// drop.
pub struct Check {
    x: FieldElement,
    y: FieldElement,
}

/// The kind of [`Operation::Add`].
pub struct Add(());

/// The kind of [`Operation::Map`].
pub struct Map(());

/// The kind of [`Operation::Decompress`].
pub struct Decompress(());

impl<A, O> Asked<A, O> {
    const fn of(of: O) -> Self {
        Self {
            of,
            asker: PhantomData,
        }
    }

    /// The engine stopped, before the operation or in it. What it observed
    /// is its driver's record.
    pub fn stopped(self, _: EngineStopped) -> Completion<A> {
        Completion::of(Err(EngineStopped))
    }
}

impl<A> Asked<A, Multiply> {
    /// The product is the point `x`, `y`.
    pub fn product(self, x: FieldElement, y: FieldElement) -> Completion<A> {
        Completion::of(Ok(Held {
            x,
            y,
            is_point: Mask::YES,
        }))
    }
}

/// Whether a check found its coordinates on the curve.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    OnCurve,
    /// They are no point's.
    Off,
}

impl<A> Asked<A, Check> {
    /// The coordinates are a point's, or not.
    pub fn verdict(self, verdict: Verdict) -> Completion<A> {
        let Check { x, y } = self.of;
        Completion::of(Ok(Held {
            x,
            y,
            is_point: match verdict {
                Verdict::OnCurve => Mask::YES,
                Verdict::Off => Mask::NO,
            },
        }))
    }
}

impl<A> Asked<A, Add> {
    /// The sum's coordinates; `None` when the two are opposite and their sum
    /// is infinity.
    pub fn sum(self, sum: Option<(FieldElement, FieldElement)>) -> Completion<A> {
        Completion::of(Ok(match sum {
            Some((x, y)) => Held {
                x,
                y,
                is_point: Mask::YES,
            },
            None => Candidate::NONE,
        }))
    }
}

impl<A> Asked<A, Map> {
    /// The value's point, which [`procedure::Mapping`] ended with.
    pub fn mapped(self, point: &Point) -> Completion<A> {
        Completion::of(Ok(Held {
            x: point.x.duplicate(),
            y: point.y.duplicate(),
            is_point: Mask::YES,
        }))
    }
}

impl<A> Asked<A, Decompress> {
    /// The point of the x, or none, which [`procedure::Decompression`] ended
    /// with.
    pub fn decompressed(self, candidate: Candidate) -> Completion<A> {
        Completion::of(Ok(candidate))
    }
}

/// One operation of the asker `A`. Its operands are lent until the engine
/// has started.
#[must_use = "start the operation"]
pub enum Operation<'a, A> {
    /// The product of a scalar and a point.
    Multiply {
        scalar: &'a Scalar,
        point: &'a Point,
        asked: Asked<A, Multiply>,
    },
    /// Whether two coordinates are a point of the curve.
    Check {
        x: &'a FieldElement,
        y: &'a FieldElement,
        asked: Asked<A, Check>,
    },
    /// The sum of two points, which may be one point twice.
    Add {
        first: &'a Point,
        second: &'a Point,
        asked: Asked<A, Add>,
    },
    /// The point a value of [`MAP_LEN`] octets is mapped to: the simplified
    /// SWU method for its number modulo p ([`procedure::Mapping`]).
    Map {
        value: &'a [u8; MAP_LEN],
        asked: Asked<A, Map>,
    },
    /// The point whose x coordinate is the number of `x` and whose y has the
    /// parity `y`, if there is one: none for a number from p on, and none
    /// where the curve's equation has no root ([`procedure::Decompression`]).
    Decompress {
        x: &'a [u8; LEN],
        y: &'a Parity,
        asked: Asked<A, Decompress>,
    },
}

/// An engine of the curve that computes one operation at a time, whose owner lends it for each.
pub trait Engine {
    /// Start `operation`, whose operands are the engine's when this returns, and await its end.
    fn start<'e, A>(
        &'e mut self,
        operation: Operation<'_, A>,
    ) -> impl Future<Output = Completion<A>> + use<'e, Self, A>;
}

/// A kind of operation: what its answer is. There are the five of
/// [`Operation`].
pub trait Kind: sealed::Sealed {
    /// What an operation of the kind answers.
    type Answer;

    /// The answer among what the engine's memories hold.
    #[doc(hidden)]
    fn read(held: Held) -> Self::Answer;
}

mod sealed {
    pub trait Sealed {}
}

impl sealed::Sealed for Multiply {}
impl sealed::Sealed for Check {}
impl sealed::Sealed for Add {}
impl sealed::Sealed for Map {}
impl sealed::Sealed for Decompress {}

impl Kind for Multiply {
    /// The product.
    type Answer = Point;

    fn read(held: Held) -> Point {
        held.coordinates()
    }
}

impl Kind for Check {
    /// The point of the checked coordinates, or none: they are off the curve.
    type Answer = Option<Point>;

    fn read(held: Held) -> Option<Point> {
        held.point()
    }
}

impl Kind for Add {
    /// None: the sum is infinity.
    type Answer = Option<Point>;

    fn read(held: Held) -> Option<Point> {
        held.point()
    }
}

impl Kind for Map {
    /// The point.
    type Answer = Point;

    fn read(held: Held) -> Point {
        held.coordinates()
    }
}

impl Kind for Decompress {
    /// The point, or none, and not which.
    type Answer = Candidate;

    fn read(held: Held) -> Candidate {
        held
    }
}

/// What an engine's memories hold after an operation, of whatever kind: two
/// numbers, and whether they are a point's. Nobody but a [`Kind`] reads it.
type Held = Candidate;

impl Candidate {
    /// The point of an operation whose answer always is one.
    const fn coordinates(&self) -> Point {
        Point {
            x: self.x.duplicate(),
            y: self.y.duplicate(),
        }
    }
}

/// An operation of the asker `A` whose kind `K` is still its type: what a
/// [`Step`] asks for. An engine takes the [`Operation`] of it.
#[must_use = "start the operation"]
pub struct Request<'a, A, K> {
    operation: Operation<'a, A>,
    kind: PhantomData<fn() -> K>,
}

impl<'a, A, K> Request<'a, A, K> {
    const fn of(operation: Operation<'a, A>) -> Self {
        Self {
            operation,
            kind: PhantomData,
        }
    }

    /// The operation, for the engine.
    pub fn into_operation(self) -> Operation<'a, A> {
        self.operation
    }
}

/// Each takes a value of the asker's type, which only the asker has.
impl<'a, A> Request<'a, A, Multiply> {
    /// The product of `scalar` and `point`.
    pub const fn multiply(_: &A, scalar: &'a Scalar, point: &'a Point) -> Self {
        Self::of(Operation::Multiply {
            scalar,
            point,
            asked: Asked::of(Multiply(())),
        })
    }
}

impl<'a, A> Request<'a, A, Check> {
    /// Whether `x` and `y` are a point's.
    pub const fn check(_: &A, x: &'a FieldElement, y: &'a FieldElement) -> Self {
        Self::of(Operation::Check {
            x,
            y,
            asked: Asked::of(Check {
                x: x.duplicate(),
                y: y.duplicate(),
            }),
        })
    }
}

impl<'a, A> Request<'a, A, Add> {
    /// The sum of `first` and `second`.
    pub const fn add(_: &A, first: &'a Point, second: &'a Point) -> Self {
        Self::of(Operation::Add {
            first,
            second,
            asked: Asked::of(Add(())),
        })
    }
}

impl<'a, A> Request<'a, A, Map> {
    /// The point `value` is mapped to.
    pub const fn map(_: &A, value: &'a [u8; MAP_LEN]) -> Self {
        Self::of(Operation::Map {
            value,
            asked: Asked::of(Map(())),
        })
    }
}

impl<'a, A> Request<'a, A, Decompress> {
    /// The point of `x` whose y has the parity `y`.
    pub const fn decompress(_: &A, x: &'a [u8; LEN], y: &'a Parity) -> Self {
        Self::of(Operation::Decompress {
            x,
            y,
            asked: Asked::of(Decompress(())),
        })
    }
}

/// A state of a core in which one operation is out: what it asks, and by its
/// kind what it is answered.
pub trait Step {
    /// The kind of its operation.
    type Kind: Kind;
    /// The operands its owner keeps for it, beside its own.
    type Lent<'a>
    where
        Self: 'a;

    /// Its operation, asked by `by`.
    fn ask<'a, A>(&'a self, lent: Self::Lent<'a>, by: &A) -> Request<'a, A, Self::Kind>;
}

/// The end of an operation of the asker `A`: made from its [`Asked`] alone.
#[must_use = "hand it to its asker"]
pub struct Completion<A> {
    end: Result<Held, EngineStopped>,
    asker: PhantomData<fn() -> A>,
}

impl<A> Completion<A> {
    const fn of(end: Result<Held, EngineStopped>) -> Self {
        Self {
            end,
            asker: PhantomData,
        }
    }

    /// The answer to what `step` asked.
    ///
    /// # Errors
    ///
    /// The engine stopped.
    pub fn answer<S: Step>(self, _step: &S) -> Result<<S::Kind as Kind>::Answer, EngineStopped> {
        self.end.map(<S::Kind as Kind>::read)
    }
}

#[cfg(test)]
mod tests;
