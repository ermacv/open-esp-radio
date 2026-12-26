#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{
    RadioPort, Released, Retired, StopRight, TransmitGate,
};
// A release takes what the engine's end makes of the retirement.
pub fn released<'id, P: RadioPort<'id>>(
    port: &mut P,
    retired: Retired<'id>,
    right: StopRight<'id>,
    gate: &mut TransmitGate<'id>,
) -> Released<'id> {
    #[cfg(ui_reject)]
    {
        let _ = gate;
        port.release(retired, right) // ui-error: E0308
    }
    #[cfg(not(ui_reject))]
    port.release(gate.rooms_home(retired), right)
}
