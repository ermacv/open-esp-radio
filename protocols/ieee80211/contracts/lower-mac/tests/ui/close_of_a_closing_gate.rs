#![no_std]
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{ClosingGate, GatePort, OpenGate};
// A closing gate offers no second closing: it ends in the port.
pub fn close<'id, P: GatePort<'id>>(
    port: &mut P,
    open: OpenGate<'_, 'id>,
    closing: ClosingGate<'_, 'id>,
    now: Instant,
) {
    let _ = (&open, &closing);
    #[cfg(ui_reject)]
    let _again = closing.begin_close(port, now); // ui-error: E0599
    #[cfg(not(ui_reject))]
    let _begun = open.begin_close(port, now);
}
