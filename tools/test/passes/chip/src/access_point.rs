//! An access point's part of the port and of the cases. Its numbers are the image's, as the composition has them.

use oer_protocols_ieee80211_contracts_lower_mac::ChannelWidth;
use oer_protocols_ieee80211_core_datapath::engine::AccessPointLayout;
pub(crate) use oer_soc_espressif_esp32s31_ieee80211::access_point::{
    AGREED, AGREEMENTS, BUFFERS, CLIENTS, GROUPS, PEERS,
};

const _: () = {
    if CLIENTS < 15 {
        panic!(
            "the cases of an access point link up to fifteen clients, and the image has fewer places"
        );
    }
};

pub(crate) type Layout = AccessPointLayout<CLIENTS, GROUPS, AGREEMENTS>;
pub(crate) const WIDTH: ChannelWidth = ChannelWidth::Mhz20;
/// The addresses of a station, which nobody is here, and of the access point.
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 3];
pub(crate) const ACCESS_POINT: [u8; 6] = [2, 0, 0, 0, 0, 1];
