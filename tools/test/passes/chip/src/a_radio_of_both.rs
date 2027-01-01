//! What the programs of the chip's port differ by: this one's radio is a station and an access point, each on the other's channel.

use oer_protocols_ieee802_wire::{Eui48, IndividualAddress, TwoAddresses};
use oer_protocols_ieee80211_contracts_lower_mac::ChannelWidth;
use oer_protocols_ieee80211_core_datapath::engine::BothLayout;
use oer_protocols_ieee80211_wire::phy::PpduBandwidth;
pub(crate) use oer_soc_espressif_esp32s31_ieee80211::access_point::CLIENTS;
pub(crate) use oer_soc_espressif_esp32s31_ieee80211::station_and_access_point::{BUFFERS, PEERS};
use oer_soc_espressif_esp32s31_ieee80211::{access_point as own, station as its};

pub(crate) type Layout =
    BothLayout<CLIENTS, { its::GROUPS }, { its::AGREEMENTS }, { own::GROUPS }, { own::AGREEMENTS }>;
pub(crate) const WIDTH: ChannelWidth = ChannelWidth::Mhz20;
pub(crate) const BANDWIDTH: PpduBandwidth = PpduBandwidth::Mhz20;
const FACTORY: [u8; 6] = [0, 0, 0, 0, 0, 1];
pub(crate) const STATION: [u8; 6] = addresses().first().get().octets();
pub(crate) const ACCESS_POINT: [u8; 6] = addresses().local().get().octets();
/// The access point that the station is linked to.
pub(crate) const ROUTER: [u8; 6] = [2, 0, 0, 0, 0, 2];

pub(crate) const fn addresses() -> TwoAddresses {
    match IndividualAddress::new(Eui48::new(FACTORY)) {
        Some(own) => TwoAddresses::of(own),
        None => panic!("one interface's address"),
    }
}
