#![no_std]
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ChannelRequest, LeasePlace};
use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
use oer_portable_time_values::Instant;

// ui-error@+1: one or more lifetime errors were found in this item
pub fn request<'id, 'foreign, K: Ieee80211Capabilities>(
    arbiter: &mut Arbiter<'id, K>,
    now: Instant,
    request: ChannelRequest<K>,
    own: LeasePlace<'id>,
    foreign: LeasePlace<'foreign>,
) {
    #[cfg(ui_reject)]
    let _answer = arbiter.request(now, request, foreign); // ui-error: lifetime may not live long enough
    // Neither brand outlives the other: rustc says each.
    // ui-error@-2: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    let _answer = arbiter.request(now, request, own);
}
