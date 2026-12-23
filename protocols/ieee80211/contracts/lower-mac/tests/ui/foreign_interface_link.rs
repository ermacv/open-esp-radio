#![no_std]
use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::{AccessPoint, Laying, Station, TxPort};
use oer_protocols_ieee80211_wire::qos::WmmAccessCategory;
// A frame is laid for one interface's link, which names the interface it
// goes as: a station's link does not lay an access point's frame.
pub fn lay<P: TxPort<WmmAccessCategory, u8, (), (), 64, 8>>(
    port: &mut P,
    room: P::Room,
    station: &P::Link<Station>,
    access_point: &P::Link<AccessPoint>,
    length: Length<64>,
) {
    let _ = (station, access_point);
    #[cfg(ui_reject)]
    let link = station;
    #[cfg(not(ui_reject))]
    let link = access_point;
    let record = 0;
    let laying = Laying { link, record, length };
    let _laid = port.lay::<AccessPoint, ()>(room, |_, _| Ok(laying)); // ui-error: E0308
}
