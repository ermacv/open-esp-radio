//! The password token of a network (PT, IEEE Std 802.11-2020, 12.4.4.2.3):
//! what hash to element derives once for its name and password, as operations
//! of a curve engine. The composition derives it with the network's
//! credential, as it does a PMK, and neither an access point nor a station
//! waits for it.
//!
//! Nine operations: for each of two hashed values an inverse, two roots and
//! a check, then the sum of the two points. The number and the kind are the
//! same for every password.

use oer_portable_crypto::curve::{
    self, Add, Completion, Exponent, Operation, Point, Power, Request, Step as Asks,
};

use super::arithmetic::{Candidates, field, operand, to_invert, token_values};
use super::computation::{Asking, Coordinates, SaeFailure};
use super::{FieldElement, SaePassword};
use zeroize::Zeroizing;

/// A network's password token.
pub struct SaeNetworkToken(Point);

impl SaeNetworkToken {
    pub(super) const fn point(&self) -> &Point {
        &self.0
    }

    /// A second zeroizing owner of the same token.
    pub(super) const fn duplicate(&self) -> Self {
        Self(self.0.duplicate())
    }
}

impl core::fmt::Debug for SaeNetworkToken {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("SaeNetworkToken(<redacted>)")
    }
}

/// The asker of a token's operations.
pub struct TokenAsker(());

/// A token being derived.
///
/// The owner starts [`Self::operation`], hands its completion to
/// [`Self::completed`] and goes on until that answers. A derivation that
/// ended is not asked again: another one begins anew.
pub struct SaeTokenDerivation {
    asker: TokenAsker,
    step: Step,
}

/// What is mapped, with what the later points need.
enum Which {
    /// The first value; the second one is this.
    First { second: Zeroizing<FieldElement> },
    /// The second value; the first one's point is this.
    Second { first: Point },
}

enum Step {
    Map(Which, Zeroizing<FieldElement>, Map, Asking),
    Add(Points, Asking),
    Ended,
}

/// The two points a token is the sum of.
struct Points {
    first: Point,
    second: Point,
}

impl Asks for Points {
    type Kind = Add;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Add> {
        Request::add(by, &self.first, &self.second)
    }
}

/// The map of one value.
enum Map {
    Inverse(Inverse),
    /// The root at the first candidate.
    First(Candidates, Root),
    /// The root at the second candidate; the first one's is there.
    Second(Candidates, Zeroizing<FieldElement>, Root),
    /// The coordinates are a point's.
    Check(Coordinates),
}

/// The inverse of this.
struct Inverse(curve::FieldElement);

impl Asks for Inverse {
    type Kind = Power;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Power> {
        Request::power(by, &self.0, Exponent::Inverse)
    }
}

/// The root of this.
struct Root(curve::FieldElement);

impl Asks for Root {
    type Kind = Power;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Power> {
        Request::power(by, &self.0, Exponent::Root)
    }
}

impl Map {
    fn new(u: &FieldElement) -> Self {
        Self::Inverse(Inverse(operand(&to_invert(u))))
    }
}

/// How the derivation goes on.
#[derive(Debug)]
pub enum SaeTokenProgress {
    /// It did not end: what is owed next, [`SaeTokenDerivation::operation`]
    /// says.
    Going,
    Derived(SaeNetworkToken),
}

impl SaeTokenDerivation {
    /// Begin the token of the network `ssid` with `password` and, if it has
    /// one, its password identifier.
    pub fn new(ssid: &[u8], password: &SaePassword, identifier: Option<&[u8]>) -> Self {
        let [first, second] =
            token_values(ssid, password.as_bytes(), identifier).map(Zeroizing::new);
        Self {
            asker: TokenAsker(()),
            step: Step::map(Which::First { second }, first),
        }
    }

    /// The next operation; `None` while one is on its way and after the end.
    pub fn operation(&mut self) -> Option<Operation<'_, TokenAsker>> {
        let Self { asker, step } = self;
        match step {
            Step::Map(_, _, map, asking @ Asking::Owed) => {
                *asking = Asking::Out;
                Some(match map {
                    Map::Inverse(inverse) => inverse.ask((), asker).into_operation(),
                    Map::First(_, root) | Map::Second(_, _, root) => {
                        root.ask((), asker).into_operation()
                    }
                    Map::Check(found) => found.ask((), asker).into_operation(),
                })
            }
            Step::Add(points, asking @ Asking::Owed) => {
                *asking = Asking::Out;
                Some(points.ask((), asker).into_operation())
            }
            Step::Map(..) | Step::Add(..) | Step::Ended => None,
        }
    }

    /// The operation ended. While none is on its way, after the end too, a
    /// completion changes nothing.
    ///
    /// # Errors
    ///
    /// The derivation ended without a token. Another one may be begun, or
    /// not.
    pub fn completed(
        &mut self,
        completion: Completion<TokenAsker>,
    ) -> Result<SaeTokenProgress, SaeFailure> {
        let next = match core::mem::replace(&mut self.step, Step::Ended) {
            Step::Map(which, u, map, Asking::Out) => map.completed(which, u, completion)?,
            Step::Add(points, Asking::Out) => {
                let token = completion
                    .answer(&points)?
                    .ok_or(SaeFailure::NoPasswordElement)?;
                return Ok(SaeTokenProgress::Derived(SaeNetworkToken(token)));
            }
            unasked @ (Step::Map(..) | Step::Add(..) | Step::Ended) => unasked,
        };
        self.step = next;
        Ok(SaeTokenProgress::Going)
    }
}

impl Step {
    /// The map of `u`, from its first operation.
    fn map(which: Which, u: Zeroizing<FieldElement>) -> Self {
        let map = Map::new(&u);
        Self::Map(which, u, map, Asking::Owed)
    }
}

impl Map {
    /// Its operation ended: what is next for the value `u`, or after it.
    fn completed(
        self,
        which: Which,
        u: Zeroizing<FieldElement>,
        completion: Completion<TokenAsker>,
    ) -> Result<Step, SaeFailure> {
        let next = match self {
            Map::Inverse(inverse) => {
                let inverse = field(&completion.answer(&inverse)?);
                let candidates = Candidates::new(&u, &inverse);
                let base = operand(&candidates.gx1);
                Map::First(candidates, Root(base))
            }
            Map::First(candidates, root) => {
                let y1 = Zeroizing::new(field(&completion.answer(&root)?));
                let base = operand(&candidates.gx2);
                Map::Second(candidates, y1, Root(base))
            }
            Map::Second(candidates, y1, root) => {
                let y2 = field(&completion.answer(&root)?);
                let (x, y) = candidates.select(&u, &y1, &y2);
                Map::Check(Coordinates {
                    x: operand(&x),
                    y: operand(&y),
                })
            }
            Map::Check(found) => {
                let point = completion
                    .answer(&found)?
                    .ok_or(SaeFailure::NoPasswordElement)?;
                return Ok(match which {
                    Which::First { second } => Step::map(Which::Second { first: point }, second),
                    Which::Second { first } => Step::Add(
                        Points {
                            first,
                            second: point,
                        },
                        Asking::Owed,
                    ),
                });
            }
        };
        Ok(Step::Map(which, u, next, Asking::Owed))
    }
}

#[cfg(test)]
pub(super) mod tests;
