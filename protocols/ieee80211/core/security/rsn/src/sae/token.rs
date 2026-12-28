//! The password token of a network (PT, IEEE Std 802.11-2024, 12.4.4.2.3):
//! what hash to element derives once for its name and password, as operations
//! of a curve engine. The composition derives it with the network's
//! credential, as it does a PMK, and neither an access point nor a station
//! waits for it.
//!
//! Three operations: the map of each of two hashed values, then the sum of
//! the two points. The number and the kind are the same for every password.

use oer_portable_crypto_contracts_engine::curve::{
    Add, Completion, MAP_LEN, Map, Operation, Point, Request, Step as Asks,
};
use oer_portable_crypto_contracts_engine::engines::Engines;
use zeroize::Zeroizing;

use super::SaePassword;
use super::computation::{Asking, SaeFailure, hash_stopped};
use super::numbers::token_values;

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

enum Step {
    /// The map of the first value; the second one is this.
    First {
        value: Value,
        second: Value,
        asking: Asking,
    },
    /// The map of the second value; the first one's point is this.
    Second {
        value: Value,
        first: Point,
        asking: Asking,
    },
    Add(Points, Asking),
    Ended,
}

/// A hashed value to map.
struct Value(Zeroizing<[u8; MAP_LEN]>);

impl Asks for Value {
    type Kind = Map;
    type Lent<'a> = ();

    fn ask<'a, A>(&'a self, (): (), by: &A) -> Request<'a, A, Map> {
        Request::map(by, &self.0)
    }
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
    ///
    /// # Errors
    ///
    /// The hash engine stopped: another may be begun.
    pub fn new<E: Engines>(
        ssid: &[u8],
        password: &SaePassword,
        identifier: Option<&[u8]>,
        engines: &mut E,
    ) -> Result<Self, SaeFailure> {
        let [value, second] = token_values(ssid, password.as_bytes(), identifier, engines)
            .map_err(hash_stopped)?
            .map(Value);
        Ok(Self {
            asker: TokenAsker(()),
            step: Step::First {
                value,
                second,
                asking: Asking::Owed,
            },
        })
    }

    /// The next operation; `None` while one is on its way and after the end.
    pub fn operation(&mut self) -> Option<Operation<'_, TokenAsker>> {
        let Self { asker, step } = self;
        match step {
            Step::First {
                value,
                asking: asking @ Asking::Owed,
                ..
            }
            | Step::Second {
                value,
                asking: asking @ Asking::Owed,
                ..
            } => {
                *asking = Asking::Out;
                Some(value.ask((), asker).into_operation())
            }
            Step::Add(points, asking @ Asking::Owed) => {
                *asking = Asking::Out;
                Some(points.ask((), asker).into_operation())
            }
            Step::First { .. } | Step::Second { .. } | Step::Add(..) | Step::Ended => None,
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
            Step::First {
                value,
                second,
                asking: Asking::Out,
            } => Step::Second {
                first: completion.answer(&value)?,
                value: second,
                asking: Asking::Owed,
            },
            Step::Second {
                value,
                first,
                asking: Asking::Out,
            } => {
                let second = completion.answer(&value)?;
                Step::Add(Points { first, second }, Asking::Owed)
            }
            Step::Add(points, Asking::Out) => {
                let token = completion
                    .answer(&points)?
                    .ok_or(SaeFailure::NoPasswordElement)?;
                return Ok(SaeTokenProgress::Derived(SaeNetworkToken(token)));
            }
            unasked @ (Step::First { .. } | Step::Second { .. } | Step::Add(..) | Step::Ended) => {
                unasked
            }
        };
        self.step = next;
        Ok(SaeTokenProgress::Going)
    }
}

#[cfg(test)]
pub(super) mod tests;
