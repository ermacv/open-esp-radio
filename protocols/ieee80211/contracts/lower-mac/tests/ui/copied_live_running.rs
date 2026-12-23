#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::LiveRunning;
// The controller's half of a run is one value: it is not copied.
pub fn copy<'id>(live: LiveRunning<'id>) -> LiveRunning<'id> {
    #[cfg(ui_reject)]
    let _second = live.clone(); // ui-error: E0599
    live
}
