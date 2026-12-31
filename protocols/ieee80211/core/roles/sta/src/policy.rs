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
    /// What a network's demand of HE is that its own access point does not meet.
    pub unmet_he: UnmetHe,
}

/// What it is to the station that a network's Basic HE-MCS And NSS Set asks for what its own access point
/// does not have, by its HE Capabilities. A set that the access point has and the station's port has not is
/// binding under either.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnmetHe {
    /// A fault of the network's, which asks for nothing: it is joined with HE.
    //
    // DEPARTURE: IEEE Std 802.11-2024, 26.17.1, asks that a STA that lacks what the set names does not join
    // the BSS as an HE one. The station joins with HE. A telephone of 2021 is known to say all zeroes as an access
    // point, eight streams of each member, and has not eight itself (Linux, `net/mac80211/mlme.c`,
    // `ieee80211_verify_sta_he_mcs_support`). The owner's word, 2026-12-31.
    Disregarded,
    /// By the letter: it is joined without HE.
    Binding,
}

#[cfg(test)]
pub(crate) mod tests;
