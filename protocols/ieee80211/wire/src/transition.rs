//! What an access point asks of a station that it would rather have elsewhere, and the refusal (IEEE Std 802.11-2024, 9.6.13.9,
//! 9.6.13.10, 11.21.7): BSS transition management.
//!
//! The station goes nowhere, so nothing of the request is read but what its answer repeats, and that it is whole as far as
//! every request is.
//!
//! Received bytes reach this module; nothing here panics on them.

use core::num::NonZeroU8;

use crate::action::{ActionCategory, WnmAction};
use crate::spectrum::DialogToken;

oer_portable_values_wire::octet_code! { "oer_protocols_ieee80211_wire::transition";
    /// What a station answers: any octet, those that are used here named.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 9.6.13.10, Table 9-539 (BTM status code definitions).
    TransitionStatus {
        /// Reject: no suitable BSS transition candidates.
        NO_SUITABLE_CANDIDATES = 7,
    }
}

/// The octets of an answer that names no network.
pub const TRANSITION_REFUSAL_LEN: usize = 5;

/// The request of an Action frame's `body` that the station go to another network, by the number that its answer repeats;
/// `None` of any other action, and of one that is cut short.
pub fn transition_request(body: &[u8]) -> Option<DialogToken> {
    // The Request Mode, the Disassociation Timer and the Validity Interval are in each.
    let [category, action, token, _, _, _, _, ..] = *body else {
        return None;
    };
    (ActionCategory::new(category) == ActionCategory::WNM
        && WnmAction::new(action) == WnmAction::BSS_TRANSITION_MANAGEMENT_REQUEST)
        .then_some(DialogToken(NonZeroU8::new(token)?))
}

/// The answer to the request of `token`: the station stays, for it knows of no network to go to. That status is one of those
/// of every kind of request (11.21.7.4), as the one without a reason is not. It asks for no delay of the network's end.
pub const fn transition_refusal(token: DialogToken) -> [u8; TRANSITION_REFUSAL_LEN] {
    [
        ActionCategory::WNM.value(),
        WnmAction::BSS_TRANSITION_MANAGEMENT_RESPONSE.value(),
        token.0.get(),
        TransitionStatus::NO_SUITABLE_CANDIDATES.value(),
        0,
    ]
}

#[cfg(test)]
mod tests;
