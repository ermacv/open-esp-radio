#![no_std]
use oer_portable_time::Instant;
use oer_protocols_ieee80211_contracts_port::{OneOnAir, ReceivePort};
// A queue's place is of a transmit port: a port that implements receive
// alone has no place on air to end, so a core bound on `ReceivePort`
// cannot reach transmit.
pub fn end<'id, P: ReceivePort<'id>>(port: &mut P, now: Instant) {
    let _ = (&port, now);
    #[cfg(ui_reject)]
    let _none: Option<OneOnAir<'_, 'id, P, ()>> = None; // ui-error: E0277
}
