#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{GatePort, LiveRunning, ShutGate};
// The gate opens by the controller's half of this installation's run:
// another installation's is not its run.
// ui-error@+1: one or more lifetime errors were found in this item
pub fn open<'a, 'b, P: GatePort<'a>>(
    port: &mut P,
    shut: ShutGate<'_, 'a>,
    own: &LiveRunning<'a>,
    foreign: &LiveRunning<'b>,
) {
    let _ = (own, foreign);
    #[cfg(ui_reject)]
    let _open = shut.open(port, foreign); // ui-error: lifetime may not live long enough
    // Neither brand outlives the other: rustc says each.
    // ui-error@-2: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    let _open = shut.open(port, own);
}
