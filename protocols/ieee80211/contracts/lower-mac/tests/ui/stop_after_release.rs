#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{RadioPort, RoomsHome, Running, StopFrom, StopRight};
pub fn stop<'id, P: RadioPort<'id>>(
    port: &mut P,
    rooms: RoomsHome<'id>,
    running: Running<'id>,
    mut right: StopRight<'id>,
) {
    drop(port.release(rooms, right));
    #[cfg(ui_reject)]
    let _after = port.stop(&mut right, StopFrom::Running(running)); // ui-error: E0382
    #[cfg(not(ui_reject))]
    drop(running);
}
