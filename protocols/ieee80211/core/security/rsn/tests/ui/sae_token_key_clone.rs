#![no_std]
use oer_protocols_ieee80211_core_security_rsn::sae::anti_clogging::SaeTokenKey;
pub fn transfer(key: SaeTokenKey) -> SaeTokenKey {
    #[cfg(ui_reject)]
    let installed = key.clone(); // ui-error: E0599
    #[cfg(not(ui_reject))]
    let installed = key;
    installed
}
