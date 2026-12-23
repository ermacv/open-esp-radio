#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{LiveRunning, PortKey, Retuning, Running};
// A retune ends both halves of the run: the machine's alone does not begin
// it.
pub fn retune<'id>(
    key: &PortKey<'id>,
    running: Running<'id>,
    live: LiveRunning<'id>,
) -> Retuning<'id> {
    let _ = &live;
    #[cfg(ui_reject)]
    let retuning = key.retune(running); // ui-error: E0061
    #[cfg(not(ui_reject))]
    let retuning = key.retune(running, live);
    retuning
}
