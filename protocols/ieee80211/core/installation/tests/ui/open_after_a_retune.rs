#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{GatePort, LiveRunning, ShutGate};
use oer_protocols_ieee80211_core_installation::Request;
// A retune's request takes the controller's half of the run: until its end
// gives one back, nothing opens the gate.
pub fn retune<'id, P: GatePort<'id>>(
    port: &mut P,
    shut: ShutGate<'_, 'id>,
    live: LiveRunning<'id>,
) -> Request<'id, u8> {
    let request = Request::retune(live, 6, &shut, None);
    let _ = &port;
    #[cfg(ui_reject)]
    let _open = shut.open(port, &live); // ui-error: E0382
    request
}
