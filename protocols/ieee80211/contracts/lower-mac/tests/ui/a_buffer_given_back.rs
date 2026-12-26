#![no_std]
use oer_protocols_ieee80211_contracts_lower_mac::{FrameRoom, Ieee80211Capabilities, TxPort};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
// A buffer that was lent goes back to its port once, and nobody writes it after.
pub fn unused<K: Ieee80211Capabilities, P: TxPort<WmmAccessCategory, u8, K, 64, 8>>(port: &mut P, mut room: P::Room) {
    room.octets().fill(0);
    port.unused(room);
    #[cfg(ui_reject)]
    room.octets().fill(1); // ui-error: E0382
}
