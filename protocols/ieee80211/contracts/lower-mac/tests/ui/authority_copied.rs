#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::ArbiterAuthority;
// One part is one value: it is not copied.
pub fn copy<'id>(authority: ArbiterAuthority<'id>) -> ArbiterAuthority<'id> {
    #[cfg(ui_reject)]
    let _second = authority.clone(); // ui-error: E0599
    authority
}
