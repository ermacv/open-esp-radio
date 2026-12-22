//! The password token of a network (PT, IEEE Std 802.11-2020, 12.4.4.2.3):
//! what hash to element derives once for its name and password, as operations
//! of a curve engine. The composition derives it with the network's
//! credential, as it does a PMK, and neither an access point nor a station
//! waits for it.
//!
//! Nine operations: for each of two hashed values an inverse, two roots and
//! a check, then the sum of the two points. The number and the kind are the
//! same for every password.

use oer_portable_crypto::curve::{self, Completion, Exponent, Operation, Point};

use super::arithmetic::{Candidates, operand, to_invert, token_values};
use super::computation::{Progress, SaeFailure, checked, power, sum};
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

/// Whether the step's operation was handed out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asking {
    Owed,
    Out,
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
    Add(Point, Point, Asking),
    Ended,
}

/// The map of one value.
enum Map {
    Inverse(curve::FieldElement),
    /// The root at the first candidate.
    First(Candidates, curve::FieldElement),
    /// The root at the second candidate; the first one's is there.
    Second(Candidates, Zeroizing<FieldElement>, curve::FieldElement),
    /// The coordinates are a point's.
    Check(curve::FieldElement, curve::FieldElement),
}

impl Map {
    fn new(u: &FieldElement) -> Self {
        Self::Inverse(operand(&to_invert(u)))
    }
}

/// How the derivation goes on.
#[derive(Debug)]
pub enum SaeTokenProgress {
    /// Another operation is owed.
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
                    Map::Inverse(base) => Operation::power(asker, base, Exponent::Inverse),
                    Map::First(_, base) | Map::Second(_, _, base) => {
                        Operation::power(asker, base, Exponent::Root)
                    }
                    Map::Check(x, y) => Operation::check(asker, x, y),
                })
            }
            Step::Add(first, second, asking @ Asking::Owed) => {
                *asking = Asking::Out;
                Some(Operation::add(asker, first, second))
            }
            Step::Map(..) | Step::Add(..) | Step::Ended => None,
        }
    }

    /// The operation ended.
    ///
    /// # Errors
    ///
    /// The derivation ended without a token. Another one may be begun, or
    /// not.
    pub fn completed(
        &mut self,
        completion: Completion<TokenAsker>,
    ) -> Result<SaeTokenProgress, SaeFailure> {
        Ok(
            match core::mem::replace(&mut self.step, Step::Ended).completed(completion)? {
                Progress::Next(step) => {
                    self.step = step;
                    SaeTokenProgress::Going
                }
                Progress::Done(token) => SaeTokenProgress::Derived(SaeNetworkToken(token)),
            },
        )
    }
}

impl Step {
    /// The map of `u`, from its first operation.
    fn map(which: Which, u: Zeroizing<FieldElement>) -> Self {
        let map = Map::new(&u);
        Self::Map(which, u, map, Asking::Owed)
    }

    fn completed(
        self,
        completion: Completion<TokenAsker>,
    ) -> Result<Progress<Self, Point>, SaeFailure> {
        Ok(match self {
            Self::Map(which, u, map, _) => {
                let next = match map {
                    Map::Inverse(_) => {
                        let candidates = Candidates::new(&u, &power(completion)?);
                        let base = operand(&candidates.gx1);
                        Map::First(candidates, base)
                    }
                    Map::First(candidates, _) => {
                        let y1 = Zeroizing::new(power(completion)?);
                        let base = operand(&candidates.gx2);
                        Map::Second(candidates, y1, base)
                    }
                    Map::Second(candidates, y1, _) => {
                        let (x, y) = candidates.select(&u, &y1, &power(completion)?);
                        Map::Check(operand(&x), operand(&y))
                    }
                    Map::Check(..) => {
                        let point = checked(completion)?.ok_or(SaeFailure::NoPasswordElement)?;
                        return Ok(Progress::Next(match which {
                            Which::First { second } => {
                                Self::map(Which::Second { first: point }, second)
                            }
                            Which::Second { first } => Self::Add(first, point, Asking::Owed),
                        }));
                    }
                };
                Progress::Next(Self::Map(which, u, next, Asking::Owed))
            }
            Self::Add(..) => Progress::Done(sum(completion)?.ok_or(SaeFailure::NoPasswordElement)?),
            // Nothing was asked after the end.
            Self::Ended => return Err(SaeFailure::AnotherAnswer),
        })
    }
}

#[cfg(test)]
pub(super) mod tests;
