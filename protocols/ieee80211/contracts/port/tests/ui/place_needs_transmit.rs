#![no_std]
use oer_portable_time::Instant;
use oer_protocols_ieee80211_contracts_port::{OneOnAir, ReceivePort, TxFacts};
// A place's transition needs the port's transmit: a port that implements
// receive alone cannot end a chain, so a core bound on `ReceivePort` cannot
// reach transmit.
pub fn end<'p, 'id, P: ReceivePort<'id>>(
    port: &mut P,
    one: &OneOnAir<'p, 'id, ()>,
    now: Instant,
) {
    let _ = (&port, one, now);
    #[cfg(ui_reject)]
    let _ = one.ended(port, TxFacts::DUE, now); // ui-error: E0277
}
