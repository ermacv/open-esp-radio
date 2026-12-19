#![no_std]
use oer_protocols_ieee80211_contracts_port::{GateClosed, GateNow, TransmitGate, TransmitPort};
// The gate's place of this installation opens this installation's closed
// gate: another installation's is not its gate.
pub fn open<'a, 'b, P: TransmitPort<'a>>(
    port: &mut P,
    place: &mut TransmitGate<'a>,
    own: GateClosed<'a>,
    foreign: GateClosed<'b>,
) {
    let _ = (&own, &foreign);
    #[cfg(ui_reject)]
    let gate = foreign; // ui-error: lifetime may not live long enough
    #[cfg(not(ui_reject))]
    let gate = own;
    if let GateNow::Shut(shut) = place.now() {
        let _ = shut.open(port, gate); // ui-error: lifetime may not live long enough
    }
}
