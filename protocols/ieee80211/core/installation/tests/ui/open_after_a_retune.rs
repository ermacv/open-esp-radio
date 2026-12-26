#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{GatePort, ShutGate};
use oer_protocols_ieee80211_core_installation::{LiveRuns, Machine, Request};
// A retune's request takes the permit for which the proof of the run is lent: from its making, before
// any step of the machine, until its end gives a permit back, nothing opens the gate.
pub fn retune<'id, P: GatePort<'id>>(
    port: &mut P,
    shut: ShutGate<'_, 'id>,
    machine: &Machine<'id, u8>,
    permit: LiveRuns<'id>,
) -> Request<'id, u8> {
    let request = Request::retune(permit, 6, &shut, None);
    let _ = (&port, machine);
    #[cfg(ui_reject)]
    if let Some(running) = machine.live(&permit) { // ui-error: E0382
        let _open = shut.open(port, running);
    }
    request
}
