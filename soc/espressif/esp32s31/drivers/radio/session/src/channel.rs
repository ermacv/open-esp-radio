//! A Wi-Fi channel as the PHY tunes it.

use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use oer_soc_espressif_esp32s31_drivers_radio_phy::{ChannelRequest, TableFrequency};
use oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth;

/// The PHY's request for `channel`, as the vendor's Wi-Fi layer makes it:
/// the channel's centre frequency (the primary's at 20 MHz, 10 MHz toward
/// the secondary at 40) and its width. It cannot fail: every 2.4-GHz
/// channel's centre is a frequency of the PHY's table, which the const
/// check below proves for each.
///
/// SOURCE: pinned `libnet80211.a`, `chm_set_current_channel` (the PHY's
/// [`PhyChannelWidth`] cites it).
pub const fn phy_channel(channel: Ghz2_4Channel) -> ChannelRequest {
    ChannelRequest {
        frequency: TableFrequency::clamped(channel.center_frequency().mhz()),
        width: match channel.width() {
            ChannelWidth::Mhz20 => PhyChannelWidth::Mhz20,
            ChannelWidth::Mhz40Above => PhyChannelWidth::Mhz40SecondaryAbove,
            ChannelWidth::Mhz40Below => PhyChannelWidth::Mhz40SecondaryBelow,
        },
    }
}

// Every 2.4-GHz channel of the Wi-Fi table names a frequency of the PHY's
// table, unclamped: the two tables agree.
const _: () = {
    let mut rows = oer_protocols_ieee80211_wire::channel::Channel::ALL.as_slice();
    while let Some((row, rest)) = rows.split_first() {
        if let Some(channel) = row.ghz2_4_channel()
            && phy_channel(channel).frequency.mhz() != channel.center_frequency().mhz()
        {
            panic!("a 2.4-GHz channel's centre is outside the PHY's frequency table");
        }
        rows = rest;
    }
};
