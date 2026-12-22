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
//! use oer_portable_crypto::block::EngineStopped;
//! use oer_portable_crypto::curve::{Completion, Exponent, FieldElement, Point};
//! use oer_portable_crypto::curve::{Power, Request, Step};
//! struct Root(FieldElement);
//! impl Step for Root {
//!     type Kind = Power;
//!     type Lent<'a> = ();
//!     fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Power> {
//!         Request::power(by, &self.0, Exponent::Root)
//!     }
//! }
//! fn read<A>(root: &Root, completion: Completion<A>) -> Result<Point, EngineStopped> {
//!     completion.answer(root)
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
//! another is then one operation of the other's.
//!
//! # What the types carry
//!
//! A [`Scalar`] is 1 to n - 1 and a [`Point`] is on the curve and is not
//! infinity. The group has a prime order, so their product is a point, and no
//! caller asks whether it is. "Not on the curve" is an answer about the data;
//! [`EngineStopped`] is the engine's one refusal, and it carries nothing.

use core::marker::PhantomData;

use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::block::EngineStopped;

/// Octets of a scalar and of a coordinate.
pub const LEN: usize = 32;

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

    /// Its octets, most significant first.
    pub const fn octets(&self) -> &[u8; LEN] {
        &self.0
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
        let (mut less, borrow) = subtract(octets, &PRIME);
        // All ones when `octets` is below p already.
        let keep = core::hint::black_box(0_u8.wrapping_sub(borrow));
        for (less, octet) in less.iter_mut().zip(octets) {
            *less = (*less & !keep) | (octet & keep);
        }
        Self(less)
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
        let (y, _) = subtract(&PRIME, &self.y.0);
        Self {
            x: self.x.duplicate(),
            y: FieldElement(y),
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

/// The one maker of an operation's completion: of the asker `A`'s operation
/// of the kind `O`. An engine keeps it while it computes.
///
/// It is spent by its use:
///
/// ```compile_fail,E0382
/// use oer_portable_crypto::{block::EngineStopped, curve::{Asked, Multiply}};
/// fn twice<A>(asked: Asked<A, Multiply>) {
///     let _first = asked.stopped(EngineStopped);
///     let _second = asked.stopped(EngineStopped);
/// }
/// ```
///
/// and answers its own kind alone:
///
/// ```compile_fail,E0599
/// use oer_portable_crypto::curve::{Asked, FieldElement, Multiply};
/// fn wrong<A>(asked: Asked<A, Multiply>, power: FieldElement) {
///     let _completion = asked.power(power);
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

/// The kind of [`Operation::Power`].
pub struct Power(());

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
            verdict: Verdict::OnCurve,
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
        Completion::of(Ok(Held { x, y, verdict }))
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
                verdict: Verdict::OnCurve,
            },
            None => Held {
                x: FieldElement::ZERO,
                y: FieldElement::ZERO,
                verdict: Verdict::Off,
            },
        }))
    }
}

impl<A> Asked<A, Power> {
    /// The power.
    pub fn power(self, power: FieldElement) -> Completion<A> {
        Completion::of(Ok(Held {
            x: power,
            y: FieldElement::ZERO,
            verdict: Verdict::OnCurve,
        }))
    }
}

/// The two powers modulo p a protocol asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exponent {
    /// (p + 1) / 4: a square root of the base when it has one, and otherwise
    /// some element whose square is another. The asker compares the square:
    /// so no answer says whether a secret base has a root.
    Root,
    /// p - 2: the inverse of the base, and zero for zero.
    Inverse,
}

impl Exponent {
    /// The exponent, most significant octet first.
    pub const fn octets(self) -> [u8; LEN] {
        match self {
            Self::Root => [
                0x3f, 0xff, 0xff, 0xff, 0xc0, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00,
            ],
            Self::Inverse => [
                0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0xfd,
            ],
        }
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
    /// A power modulo p.
    Power {
        base: &'a FieldElement,
        exponent: Exponent,
        asked: Asked<A, Power>,
    },
}

/// A kind of operation: what its answer is. There are the four of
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
impl sealed::Sealed for Power {}

impl Kind for Multiply {
    /// The product.
    type Answer = Point;

    fn read(held: Held) -> Point {
        held.point()
    }
}

impl Kind for Check {
    /// The point of the checked coordinates, or none: they are off the curve.
    type Answer = Option<Point>;

    fn read(held: Held) -> Option<Point> {
        held.checked()
    }
}

impl Kind for Add {
    /// None: the sum is infinity.
    type Answer = Option<Point>;

    fn read(held: Held) -> Option<Point> {
        held.checked()
    }
}

impl Kind for Power {
    /// The power.
    type Answer = FieldElement;

    fn read(held: Held) -> FieldElement {
        held.x.duplicate()
    }
}

/// What an engine's memories hold after an operation, of whatever kind: two
/// numbers and a verdict. Nobody but a [`Kind`] reads it. Erased on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Held {
    x: FieldElement,
    y: FieldElement,
    #[zeroize(skip)]
    verdict: Verdict,
}

impl Held {
    const fn point(&self) -> Point {
        Point {
            x: self.x.duplicate(),
            y: self.y.duplicate(),
        }
    }

    const fn checked(&self) -> Option<Point> {
        match self.verdict {
            Verdict::OnCurve => Some(self.point()),
            Verdict::Off => None,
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

impl<'a, A> Request<'a, A, Power> {
    /// `base` to the power of `exponent`.
    pub const fn power(_: &A, base: &'a FieldElement, exponent: Exponent) -> Self {
        Self::of(Operation::Power {
            base,
            exponent,
            asked: Asked::of(Power(())),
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
