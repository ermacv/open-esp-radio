//! The channel of both boards.
use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};

/// Both boards' channel with `ht40`: 9 and 13, the primary 9.
#[cfg(feature = "ht40")]
pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(9, ChannelWidth::Mhz40Above) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 9 with 13 above it is a 2.4-GHz channel"),
};
/// The stand's busy channel, 20 MHz.
#[cfg(not(feature = "ht40"))]
pub(crate) const CHANNEL: Ghz2_4Channel = match Ghz2_4Channel::new(
    // MEASURE: channel 6 for the row of a busy one.
    if option_env!("OER_CHANNEL_6").is_some() {
        6
    } else {
        13
    },
    ChannelWidth::Mhz20,
) {
    Ok(channel) => channel,
    Err(_) => panic!("channel 13 at 20 MHz is a 2.4-GHz channel"),
};
