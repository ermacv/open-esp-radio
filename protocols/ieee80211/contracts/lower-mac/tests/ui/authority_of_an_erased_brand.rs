#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::ArbiterAuthority;
use oer_protocols_radio_contracts_installation::{LocalId, Root};
// A part does not leave its installation for `'static`, also when its path
// names no brand and its type is erased.
pub trait Erased {}
impl<T> Erased for T {}

pub fn erase<'p>(authority: ArbiterAuthority<'p, Root<LocalId<'static>>>) -> impl Erased + 'static {
    #[cfg(ui_reject)]
    return authority; // ui-error: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    drop(authority)
}
