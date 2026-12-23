#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::ArbiterAuthority;
// Even a brand that outlives another does not shrink to it.
pub fn shrink<'long: 'short, 'short>(
    own: ArbiterAuthority<'short>,
    longer: ArbiterAuthority<'long>,
) -> ArbiterAuthority<'short> {
    let _ = (&own, &longer);
    #[cfg(ui_reject)]
    return longer; // ui-error: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    own
}
