#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{GatePort, LiveRunning, OpenGate, ShutGate};
// An open gate offers no opening: a shut gate does.
pub fn open<'id, P: GatePort<'id>>(
    port: &mut P,
    shut: ShutGate<'_, 'id>,
    open: OpenGate<'_, 'id>,
    live: &LiveRunning<'id>,
) {
    let _ = (&shut, &open);
    #[cfg(ui_reject)]
    let _again = open.open(port, live); // ui-error: E0599
    #[cfg(not(ui_reject))]
    let _open = shut.open(port, live);
}
