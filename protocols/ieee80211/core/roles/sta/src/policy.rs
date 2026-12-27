//! The application's numbers: every time and count the station waits by. The core names none of
//! them; the crate's README lists the vendor's.

use core::num::NonZeroU8;

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;

use crate::join::association::StaAssociationPolicy;
use crate::join::sae::StaSaePolicy;
use crate::link_monitor::StaLinkPolicy;

/// The values of a [`StaPolicy`], before their check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaPolicyValues {
    /// How long the answer to an Open System Authentication is awaited behind its acknowledgement.
    pub authentication: Duration,
    /// How many times such an Authentication is sent at the most.
    pub authentications: NonZeroU8,
    /// The association's times.
    pub association: StaAssociationPolicy,
    /// The times of an SAE exchange.
    pub sae: StaSaePolicy,
    /// How long the first message of a handshake is awaited behind the association.
    pub message1: Duration,
    /// How long the third is, from the first Message 1 on: one that comes again, which anybody can
    /// send, does not move the end. A renewal's Message 4 has as long to be delivered.
    pub message3: Duration,
    /// The numbers of the SA Query by which the station asks its access point about the association.
    pub sa_query: SaQueryNumbers,
    /// How long a frame with no deadline of its own may wait for the air: a farewell, and what a
    /// connected station sends.
    pub frame: Duration,
    /// How long a silent access point is waited for.
    pub link: StaLinkPolicy,
}

/// The application's numbers, checked: every time is some time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaPolicy(StaPolicyValues);

/// A time of the values is zero, so they are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaPolicyZeroTime;

impl StaPolicy {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// [`StaPolicyZeroTime`].
    pub const fn new(values: StaPolicyValues) -> Result<Self, StaPolicyZeroTime> {
        let mut times: &[Duration] = &[
            values.authentication,
            values.association.answer,
            values.association.retry,
            values.sae.commit,
            values.sae.confirm,
            values.message1,
            values.message3,
            values.sa_query.retry,
            values.sa_query.timeout,
            values.frame,
            values.link.silence,
            values.link.answered,
            values.link.probe,
        ];
        while let [time, rest @ ..] = times {
            if time.is_zero() {
                return Err(StaPolicyZeroTime);
            }
            times = rest;
        }
        Ok(Self(values))
    }

    /// Its values.
    pub const fn values(&self) -> &StaPolicyValues {
        &self.0
    }
}

#[cfg(test)]
pub(crate) mod tests;
