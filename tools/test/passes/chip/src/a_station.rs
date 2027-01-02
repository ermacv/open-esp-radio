//! A station's part of the port and of the cases. Its numbers are the image's, as the composition has them.

use oer_protocols_ieee80211_contracts_lower_mac::ChannelWidth;
use oer_protocols_ieee80211_core_datapath::engine::StationLayout;
use oer_protocols_ieee80211_wire::phy::PpduBandwidth;
pub(crate) use oer_soc_espressif_esp32s31_ieee80211::station::{
    AGREED, AGREEMENTS, BUFFERS, GROUPS, PEERS,
};

pub(crate) type Layout = StationLayout<GROUPS, AGREEMENTS>;
/// Whole chains of whole frames last less than an aggregate may.
pub(crate) const WIDTH: ChannelWidth = ChannelWidth::Mhz40Above;
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 1];
/// The access point that it is linked to.
pub(crate) const ROUTER: [u8; 6] = [2, 0, 0, 0, 0, 2];
/// Nobody is one here.
pub(crate) const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 3];
pub(crate) const BANDWIDTH: PpduBandwidth = PpduBandwidth::Mhz40;
