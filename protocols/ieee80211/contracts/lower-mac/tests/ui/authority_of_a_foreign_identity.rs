#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::ArbiterAuthority;
use oer_protocols_radio_contracts_installation::{Child, LocalId, Root};
// The brand and the component index alike, the identity at the path's root
// still tells two parts apart.
// ui-error@+1: one or more lifetime errors were found in this item
pub fn select<'p, 'first, 'second>(
    own: ArbiterAuthority<'p, Child<Root<LocalId<'first>>, 0>>,
    foreign: ArbiterAuthority<'p, Child<Root<LocalId<'second>>, 0>>,
) -> ArbiterAuthority<'p, Child<Root<LocalId<'first>>, 0>> {
    let _ = (&own, &foreign);
    #[cfg(ui_reject)]
    return foreign; // ui-error: lifetime may not live long enough
    // Neither brand outlives the other: rustc says each.
    // ui-error@-2: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    own
}
