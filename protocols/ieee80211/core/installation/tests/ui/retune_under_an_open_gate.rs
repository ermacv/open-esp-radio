#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{LiveRunning, OpenGate, ShutGate};
use oer_protocols_ieee80211_core_installation::Request;
// A retune is asked under the shut gate: an open gate's view does not ask
// it.
pub fn retune<'id>(
    shut: ShutGate<'_, 'id>,
    open: OpenGate<'_, 'id>,
    live: LiveRunning<'id>,
) -> Request<'id, u8> {
    let _ = (&shut, &open);
    #[cfg(ui_reject)]
    let gate = &open;
    #[cfg(not(ui_reject))]
    let gate = &shut;
    Request::retune(live, 6, gate, None) // ui-error: E0308
}
