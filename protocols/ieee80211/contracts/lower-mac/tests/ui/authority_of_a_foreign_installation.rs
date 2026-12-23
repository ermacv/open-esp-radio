#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::ArbiterAuthority;
// The brand is invariant: a fresh installation's part does not pass for
// the captured outer installation's.
pub fn retain(place: &mut Option<ArbiterAuthority<'static>>) {
    let mut fresh_installation = |authority: ArbiterAuthority<'_>| {
        #[cfg(ui_reject)]
        {
            *place = Some(authority); // ui-error: E0521
        }
        #[cfg(not(ui_reject))]
        drop(authority);
    };
    // The same universal bound as the installation factory: no caller can
    // choose the fresh brand to be the captured one.
    let _: &mut dyn for<'fresh> FnMut(ArbiterAuthority<'fresh>) = &mut fresh_installation;
}
