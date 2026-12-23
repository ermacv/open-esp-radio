#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{ArbiterAuthority, ArbiterPool};
use oer_protocols_radio_contracts_installation::Mint;
// Only an installation's mint makes a part.
pub fn make<'id>(mint: Mint<'id, ArbiterPool>) -> ArbiterAuthority<'id> {
    let _ = &mint;
    #[cfg(ui_reject)]
    let authority = ArbiterAuthority { brand: core::marker::PhantomData }; // ui-error: E0451
    #[cfg(not(ui_reject))]
    let authority = mint.into_pools();
    authority
}
