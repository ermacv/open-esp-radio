#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::Running;
// A run is one value: it is not copied.
pub fn copy<'id>(running: Running<'id>) -> Running<'id> {
    #[cfg(ui_reject)]
    let _second = running.clone(); // ui-error: E0599
    running
}
