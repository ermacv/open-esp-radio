#![no_std]
use oer_protocols_ieee80211_core_arbiter::{Arbiter, Lease};
use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;

// ui-error@+1: one or more lifetime errors were found in this item
pub fn release<'id, 'foreign, K: Ieee80211Capabilities>(
    arbiter: &mut Arbiter<'id, K>,
    own: Lease<'id, K>,
    foreign: Lease<'foreign, K>,
) {
    #[cfg(ui_reject)]
    arbiter.release(foreign); // ui-error: lifetime may not live long enough
    // Neither brand outlives the other: rustc says each.
    // ui-error@-2: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    arbiter.release(own);
}
