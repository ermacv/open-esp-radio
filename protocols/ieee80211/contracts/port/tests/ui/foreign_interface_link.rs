#![no_std]
use oer_portable_bounded::Length;
use oer_protocols_ieee80211_contracts_port::{AccessPoint, Station, TxPort};
// A frame is laid for one interface's link, which names the interface it
// goes as: a station's link does not lay an access point's frame.
pub fn lay<P: TxPort<u8, u8, (), (), 64, 8>>(
    port: &mut P,
    station: &P::Link<Station>,
    access_point: &P::Link<AccessPoint>,
    length: Length<64>,
) {
    let _ = (station, access_point);
    #[cfg(ui_reject)]
    let _laid = port.lay::<AccessPoint>(0, station, 0, |_| length); // ui-error: E0308
    #[cfg(not(ui_reject))]
    let _laid = port.lay::<AccessPoint>(0, access_point, 0, |_| length);
}
