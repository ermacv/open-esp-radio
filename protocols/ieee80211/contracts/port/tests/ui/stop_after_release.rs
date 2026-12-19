#![no_std]
use oer_protocols_ieee80211_contracts_port::{RadioPort, Retired, Running, StopFrom, StopRight};
pub fn stop<'id, P: RadioPort<'id>>(
    port: &mut P,
    retired: Retired<'id>,
    running: Running<'id>,
    right: StopRight<'id>,
    closing: P::Closing,
) {
    drop(port.release(retired, right));
    #[cfg(ui_reject)]
    let _after = port.stop(&mut right, StopFrom::Running(running, closing)); // ui-error: E0382
    #[cfg(not(ui_reject))]
    drop((running, closing));
}
