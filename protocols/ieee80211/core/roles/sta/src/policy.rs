//! The application's numbers: every time and count the station waits by. The core names none of
//! them; the crate's README lists the vendor's.

use core::num::NonZeroU8;

use oer_portable_time_values::NonZeroDuration;
use oer_protocols_ieee80211_core_security_rsn::sa_query::SaQueryNumbers;

use crate::join::association::StaAssociationPolicy;
use crate::join::sae::StaSaePolicy;
use crate::link_monitor::StaLinkPolicy;

/// The application's numbers. Each time is some time, by its type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StaPolicy {
    /// How long the answer to an Open System Authentication is awaited behind its acknowledgement.
    pub authentication: NonZeroDuration,
    /// How many times such an Authentication is sent at the most.
    pub authentications: NonZeroU8,
    /// The association's times.
    pub association: StaAssociationPolicy,
    /// The times of an SAE exchange.
    pub sae: StaSaePolicy,
    /// How long the first message of a handshake is awaited behind the association.
    pub message1: NonZeroDuration,
    /// How long the third is, from the first Message 1 on: one that comes again, which anybody can
    /// send, does not move the end. A renewal's Message 4 has as long to be delivered.
    pub message3: NonZeroDuration,
    /// The numbers of the SA Query by which the station asks its access point about the association.
    pub sa_query: SaQueryNumbers,
    /// How long a frame with no deadline of its own may wait for the air: a farewell, and what a
    /// connected station sends.
    pub frame: NonZeroDuration,
    /// How long a silent access point is waited for.
    pub link: StaLinkPolicy,
}

#[cfg(test)]
pub(crate) mod tests;
