//! A station's side of SAE: its three computations, as operations of a curve
//! engine, one at a time.
//!
//! A station makes its own Commit ([`SaeCommitting`]), holds it while the
//! access point's is awaited ([`SaeCommitted`]) and computes the keys of both
//! ([`SaeKeying`]), the access point's point checked first. Each is given up
//! for the next one, and any of them by being dropped: its secrets erase.
//! Frames, time and who owns an operation that outlives its exchange are the
//! role's.

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::sae::{SaeCommitValues, SaeOfferedCommit};
use oer_protocols_ieee80211_wire::security::SaePwe;

use super::computation::{
    Asking, Claimed, Commits, ElementPart, KeysPart, OwnCommit, OwnPart, PeerCommit, Progress,
    SaeCredential, SaeFailure,
};
use super::{Likeness, SaeError, SaeKeys, SaeUnread, likeness};

/// The asker of a station's operations.
pub struct StationAsker(());

/// Whether a computation has an operation on its way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeComputing {
    /// The next one is owed.
    Owed,
    /// Its completion comes.
    Out,
}

impl From<Asking> for SaeComputing {
    fn from(asking: Asking) -> Self {
        match asking {
            Asking::Owed => Self::Owed,
            Asking::Out => Self::Out,
        }
    }
}

/// The station's Commit, being computed.
pub struct SaeCommitting {
    local: Eui48,
    peer: Eui48,
    part: OwnPart,
    asking: Asking,
    asker: StationAsker,
}

impl SaeCommitting {
    /// The Commit of the station `local` to the access point `peer`, by the
    /// password element of `method`.
    ///
    /// # Errors
    ///
    /// The hash engine stopped: the exchange does not begin.
    pub fn new<E: Engines>(
        credential: &SaeCredential,
        method: SaePwe,
        (local, peer): (Eui48, Eui48),
        engines: &mut E,
    ) -> Result<Self, SaeFailure> {
        Ok(Self {
            local,
            peer,
            part: OwnPart::Element(ElementPart::new(method, credential, local, peer, engines)?),
            asking: Asking::Owed,
            asker: StationAsker(()),
        })
    }

    pub fn computing(&self) -> SaeComputing {
        self.asking.into()
    }

    /// The next operation; `None` while one is on its way.
    pub fn operation<'a>(
        &'a mut self,
        credential: &'a SaeCredential,
    ) -> Option<Operation<'a, StationAsker>> {
        self.asking.hand_out()?;
        Some(self.part.operation(&self.asker, credential))
    }

    /// The operation ended. The Commit's two numbers are drawn from `random`
    /// once its password element is there.
    ///
    /// # Errors
    ///
    /// The exchange is over.
    pub fn completed<E: Engines, R: RandomSource>(
        self,
        completion: Completion<StationAsker>,
        credential: &SaeCredential,
        lent: (&mut E, &mut R),
    ) -> Result<Progress<Self, SaeCommitted>, SaeFailure> {
        let Self {
            local,
            peer,
            mut part,
            asker,
            ..
        } = self;
        Ok(
            match part.completed(completion, credential, (local, peer), lent)? {
                None => Progress::Next(Self {
                    local,
                    peer,
                    part,
                    asking: Asking::Owed,
                    asker,
                }),
                Some(own) => Progress::Done(SaeCommitted { own, asker }),
            },
        )
    }
}

/// The station's Commit, made.
pub struct SaeCommitted {
    own: OwnCommit,
    asker: StationAsker,
}

/// An access point's Commit whose numbers are in their ranges: one to compute
/// with, its point still to be checked.
pub struct SaeClaim(Claimed);

impl SaeCommitted {
    /// The Commit's scalar and element.
    pub const fn values(&self) -> &SaeCommitValues {
        &self.own.values
    }

    /// Look at the access point's Commit; nothing is computed but the salt of a long list
    /// of rejected groups.
    ///
    /// # Errors
    ///
    /// It is the station's own, sent back ([`SaeError::Reflection`]), which
    /// answers nothing. Else the exchange fails: one of its two values is the station's own
    /// ([`SaeError::HalfReflected`]), or a number is out of its range, or the engine stopped.
    pub fn offered<E: Engines>(
        &self,
        peer: SaeOfferedCommit<'_>,
        engines: &mut E,
    ) -> Result<SaeClaim, SaeUnread> {
        match likeness(&peer.values, &self.own.values) {
            Likeness::Another => {}
            Likeness::Same => return Err(SaeError::Reflection.into()),
            Likeness::Half => return Err(SaeError::HalfReflected.into()),
        }
        // The access point salts the keyseed with the groups that it names, and the station, which names none, with
        // the same (IEEE Std 802.11-2024, 12.4.5.4).
        Claimed::new(peer.values, peer.rejected_groups, engines).map(SaeClaim)
    }

    /// Compute the keys with the access point's Commit. This one stays where it is, and is lent to each step.
    pub fn keying(&self, SaeClaim(claimed): SaeClaim) -> SaeKeying {
        SaeKeying {
            step: Step::Check(claimed),
            asking: Asking::Owed,
        }
    }
}

/// What of the keys is next.
enum Step {
    /// Whether the access point's element is a point.
    Check(Claimed),
    Keys(PeerCommit, KeysPart),
    /// Nothing: they are made, or never will be.
    Over,
}

/// The keys of both Commits, being computed: the station's own is lent to each step.
pub struct SaeKeying {
    step: Step,
    asking: Asking,
}

impl SaeKeying {
    pub fn computing(&self) -> SaeComputing {
        self.asking.into()
    }

    /// The next operation with the station's Commit `own`; `None` while one is on its way.
    pub fn operation<'a>(
        &'a mut self,
        SaeCommitted { own, asker }: &'a SaeCommitted,
    ) -> Option<Operation<'a, StationAsker>> {
        // Once it is over the last operation stays out.
        self.asking.hand_out()?;
        match &self.step {
            Step::Check(claimed) => Some(claimed.operation(asker)),
            Step::Keys(peer, part) => Some(part.operation(asker, Commits { own, peer })),
            Step::Over => None,
        }
    }

    /// The operation ended: the keys, or `None` while another one is owed.
    ///
    /// # Errors
    ///
    /// The exchange is over.
    pub fn completed<E: Engines>(
        &mut self,
        SaeCommitted { own, .. }: &SaeCommitted,
        completion: Completion<StationAsker>,
        engines: &mut E,
    ) -> Result<Option<SaeKeys>, SaeFailure> {
        let ended = match &mut self.step {
            Step::Check(claimed) => match claimed.completed(completion) {
                Ok(peer) => {
                    self.step = Step::Keys(peer, KeysPart::new());
                    Ok(None)
                }
                Err(failure) => Err(failure),
            },
            Step::Keys(peer, part) => part.completed(completion, Commits { own, peer }, engines),
            Step::Over => return Ok(None),
        };
        if !matches!(ended, Ok(None)) {
            self.step = Step::Over;
            return ended;
        }
        self.asking = Asking::Owed;
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
